//! Frozen, explicitly consented whole-conversation learning notes.
use super::*;
use sha2::{Digest, Sha256};

const CHUNK_BYTES: usize = 24_000;

pub(super) fn schema(c: &Connection) -> Result<()> {
    let columns: Vec<String> = c.prepare("PRAGMA table_info(distill_batches)")?.query_map([], |r| r.get(1))?.collect::<rusqlite::Result<_>>()?;
    for (name, definition) in [("conversation", "TEXT"), ("model", "TEXT NOT NULL DEFAULT ''"), ("progress", "TEXT NOT NULL DEFAULT ''"), ("suggestion_id", "TEXT")] {
        if !columns.iter().any(|x| x == name) { c.execute(&format!("ALTER TABLE distill_batches ADD COLUMN {name} {definition}"), [])?; }
    }
    let columns: Vec<String> = c.prepare("PRAGMA table_info(suggestions)")?.query_map([], |r| r.get(1))?.collect::<rusqlite::Result<_>>()?;
    if !columns.iter().any(|x| x == "batch_id") {
        c.execute("ALTER TABLE suggestions ADD COLUMN batch_id TEXT", [])?;
    }
    c.execute_batch("
CREATE TABLE IF NOT EXISTS learning_previews(conversation TEXT PRIMARY KEY,workspace TEXT NOT NULL,input_hash TEXT NOT NULL,source_hash TEXT NOT NULL,plan TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS learning_settings(workspace TEXT PRIMARY KEY,format TEXT NOT NULL,supplement INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS distill_sources(batch TEXT NOT NULL,conversation TEXT NOT NULL,PRIMARY KEY(batch,conversation));
CREATE TABLE IF NOT EXISTS suggestion_sources(suggestion TEXT NOT NULL,conversation TEXT NOT NULL,PRIMARY KEY(suggestion,conversation));
CREATE TRIGGER IF NOT EXISTS distill_source_insert AFTER INSERT ON distill_batches BEGIN
 INSERT OR IGNORE INTO distill_sources SELECT NEW.id,t.conversation FROM json_each(NEW.snapshot,'$.entries') e JOIN turns t ON t.id=json_extract(e.value,'$.turn');
 INSERT OR IGNORE INTO distill_sources SELECT NEW.id,NEW.conversation WHERE NEW.conversation IS NOT NULL;
END;
CREATE TRIGGER IF NOT EXISTS suggestion_source_insert AFTER INSERT ON suggestions BEGIN
 INSERT OR IGNORE INTO suggestion_sources SELECT NEW.id,t.conversation FROM json_each(NEW.turns) e JOIN turns t ON t.id=e.value;
END;
CREATE TRIGGER IF NOT EXISTS suggestion_source_update AFTER UPDATE OF turns ON suggestions BEGIN
 INSERT OR IGNORE INTO suggestion_sources SELECT NEW.id,t.conversation FROM json_each(NEW.turns) e JOIN turns t ON t.id=e.value;
END;
CREATE INDEX IF NOT EXISTS distill_conversation_latest ON distill_batches(conversation,created);
")?;
    if c.query_row("SELECT value FROM preferences WHERE key='learning.provenance.v1'", [], |r| r.get::<_, String>(0)).optional()?.is_none() {
        c.execute_batch("INSERT OR IGNORE INTO distill_sources SELECT b.id,t.conversation FROM distill_batches b,json_each(b.snapshot,'$.entries') e JOIN turns t ON t.id=json_extract(e.value,'$.turn');
INSERT OR IGNORE INTO suggestion_sources SELECT s.id,t.conversation FROM suggestions s,json_each(s.turns) e JOIN turns t ON t.id=e.value;
INSERT OR REPLACE INTO preferences VALUES('learning.provenance.v1','1');")?;
    }
    Ok(())
}
fn text<'a>(r: &'a Value, key: &str) -> Result<&'a str> { r[key].as_str().with_context(|| format!("{key}가 필요합니다")) }
fn ids<'a>(c: &Connection, r: &'a Value) -> Result<(&'a str, &'a str)> {
    let (w, id) = (text(r,"workspace_id")?, text(r,"conversation_id")?);
    uuid::Uuid::parse_str(w).context("잘못된 과목 ID")?;
    uuid::Uuid::parse_str(id).context("잘못된 대화 ID")?;
    anyhow::ensure!(c.query_row("SELECT EXISTS(SELECT 1 FROM conversations WHERE id=?1 AND workspace=?2)",params![id,w],|r| r.get::<_,bool>(0))?, "이 과목에서 대화를 찾을 수 없습니다");
    Ok((w,id))
}
fn hash(value: &Value) -> String { hex::encode(Sha256::digest(value.to_string().as_bytes())) }
fn source(c: &Connection, id: &str) -> Result<Value> {
    let mut q = c.prepare("SELECT id,user,answer,state,images,context,error FROM turns WHERE conversation=?1 ORDER BY rowid")?;
    let turns = q.query_map([id], |r| {
        let context: String = r.get(5)?;
        Ok(json!({"turn":r.get::<_,String>(0)?,"question":r.get::<_,String>(1)?,"answer":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?,"images":r.get::<_,i64>(4)?,"context":serde_json::from_str::<Value>(&context).unwrap_or(Value::String(context)),"error":r.get::<_,String>(6)?}))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    anyhow::ensure!(!turns.is_empty() && turns.iter().any(|t| !t["question"].as_str().unwrap_or("").trim().is_empty() || !t["answer"].as_str().unwrap_or("").trim().is_empty()), "정리할 대화가 비어 있어요");
    anyhow::ensure!(!turns.iter().any(|t| t["state"] == "running"), "답변이 진행 중인 대화는 정리할 수 없어요");
    let images: i64 = turns.iter().map(|t| t["images"].as_i64().unwrap_or(0)).sum();
    let attachments: usize = turns.iter().map(|t| if let Some(a)=t["context"].as_array() {a.len()} else if t["context"].is_object() {1} else {0}).sum();
    let mut warnings = Vec::new();
    if images > 0 { warnings.push("이미지 원본은 보관되지 않아 이미지 내용을 확인할 수 없습니다. 대화에 남은 설명만 사용합니다."); }
    if turns.iter().any(|t| t["state"] != "completed") { warnings.push("완료되지 않은 답변이 포함되어 있습니다. 불완전하거나 근거가 없는 내용은 확인 필요로 표시합니다."); }
    Ok(json!({"conversation_id":id,"turns":turns,"attachment_count":attachments,"image_count":images,"warnings":warnings}))
}
fn chunks(input: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut rest = input;
    while !rest.is_empty() {
        let mut end = rest.len().min(CHUNK_BYTES);
        while !rest.is_char_boundary(end) { end -= 1; }
        result.push(&rest[..end]); rest = &rest[end..];
    }
    result
}
fn batch_id<'a>(c: &Connection, r: &'a Value, w: &str, conversation: &str) -> Result<&'a str> {
    let id = text(r,"batch_id")?;
    uuid::Uuid::parse_str(id).context("잘못된 정리 ID")?;
    anyhow::ensure!(c.query_row("SELECT EXISTS(SELECT 1 FROM distill_batches WHERE id=?1 AND workspace=?2 AND conversation=?3)",params![id,w,conversation],|r|r.get::<_,bool>(0))?, "이 대화의 정리를 찾을 수 없습니다");
    Ok(id)
}
pub(super) fn handle(root: &Path, c: &Connection, r: &Value) -> Result<Value> {
    let (w,id) = ids(c,r)?;
    match text(r,"op")? {
        "distill.conversation.preview" => {
            let source = source(c,id)?;
            let settings = skills::settings(root);
            let chat_provider: String = c.query_row("SELECT provider FROM conversations WHERE id=?1",[id],|r|r.get(0))?;
            let provider = skills::helper_provider(&settings,"distill",&chat_provider);
            let catalog = chat::usable_models(root,provider)?;
            let route = skills::stage_plan_for(root,provider,settings["organize_mode"].as_str().unwrap_or("auto"),&catalog,&["distill"])?["stages"]["distill"].clone();
            anyhow::ensure!(route["model"].as_str().is_some_and(|s| !s.is_empty()),"사용할 정리 모델이 없습니다");
            let skill = skills::load(root,"learning-note","")?;
            let n = chunks(&source.to_string()).len();
            let plan = json!({"provider":route["provider"],"model":route["model"],"effort":route["effort"],"chunk_count":n,"call_count":if n==1 {1} else {n+1},"skill":skill.text,"schema":skill.schema,"fingerprint":skill.fingerprint});
            let source_hash = hash(&source);
            let input_hash = hash(&json!({"source_hash":source_hash,"plan":plan}));
            c.execute("INSERT OR REPLACE INTO learning_previews VALUES(?1,?2,?3,?4,?5)",params![id,w,input_hash,source_hash,plan.to_string()])?;
            let (format,supplement) = c.query_row("SELECT format,supplement FROM learning_settings WHERE workspace=?1",[w],|r|Ok((r.get::<_,String>(0)?,r.get::<_,bool>(1)?))).optional()?.unwrap_or(("auto".into(),false));
            let guidance = crate::ontology::guidance(&crate::knowledge::db(root)?,w)?;
            Ok(json!({"conversation_id":id,"input_hash":input_hash,"turn_count":source["turns"].as_array().unwrap().len(),"attachment_count":source["attachment_count"],"image_count":source["image_count"],"chunk_count":n,"call_count":plan["call_count"],"provider":plan["provider"],"model":plan["model"],"effort":plan["effort"],"format":format,"supplement":supplement,"guidance":guidance,"warnings":source["warnings"]}))
        }
        "distill.conversation.start" => {
            let _lock = chat::ExecutionLock::chat_turn(root)?;
            let tx = c.unchecked_transaction()?;
            // Take the write reservation before reading the frozen source or checking duplicates.
            tx.execute("UPDATE learning_previews SET input_hash=input_hash WHERE conversation=?1",[id])?;
            let source = source(&tx,id)?;
            let (expected,source_hash,plan): (String,String,String) = tx.query_row("SELECT input_hash,source_hash,plan FROM learning_previews WHERE conversation=?1 AND workspace=?2",params![id,w],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.context("먼저 정리 미리보기를 확인해 주세요")?;
            anyhow::ensure!(text(r,"input_hash")? == expected && hash(&source)==source_hash,"대화가 바뀌었습니다. 미리보기를 다시 확인해 주세요");
            let mut plan: Value = serde_json::from_str(&plan)?;
            for field in ["provider","model","effort"] { anyhow::ensure!(text(r,field)? == text(&plan,field)?,"동의한 공급자·모델·추론 강도가 바뀌었습니다"); }
            let format = text(r,"format")?;
            anyhow::ensure!(["auto","deep","practice"].contains(&format),"잘못된 학습 노트 형식");
            let supplement = r["supplement"].as_bool().context("추가 설명 허용 여부가 필요합니다")?;
            let guidance = text(r,"guidance")?;
            anyhow::ensure!(guidance.len()<=4000,"정리 지침은 4,000바이트 이내로 적어 주세요");
            anyhow::ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM distill_batches WHERE conversation=?1 AND state IN ('queued','running','yielding'))",[id],|r|r.get::<_,bool>(0))?,"이미 이 대화를 정리하는 중이에요");
            plan["format"]=json!(format); plan["supplement"]=json!(supplement); plan["guidance"]=json!(guidance.trim());
            let batch = uuid::Uuid::new_v4().to_string();
            tx.execute("INSERT INTO distill_batches(id,workspace,provider,model,conversation,state,automatic,snapshot,progress,created,updated) VALUES(?1,?2,?3,?4,?5,'queued',0,?6,'정리 대기 중',?7,?7)",params![batch,w,plan["provider"].as_str(),plan["model"].as_str(),id,json!({"kind":"conversation","source":source,"plan":plan}).to_string(),now()])?;
            tx.execute("INSERT OR REPLACE INTO learning_settings VALUES(?1,?2,?3)",params![w,format,supplement])?;
            crate::ontology::handle(root,&json!({"op":"ontology.guidance.set","workspace_id":w,"text":guidance}))?;
            tx.commit()?;
            drop(_lock);
            kick(root,c)?;
            Ok(json!({"batch_id":batch}))
        }
        "distill.conversation.status" => {
            kick(root,c)?;
            let batch = c.query_row("SELECT b.id,CASE b.state WHEN 'yielding' THEN 'queued' ELSE b.state END,b.progress,b.error,b.suggestion_id,b.provider,b.model,s.state FROM distill_batches b LEFT JOIN suggestions s ON s.id=b.suggestion_id WHERE b.conversation=?1 AND b.workspace=?2 ORDER BY b.created DESC,b.rowid DESC LIMIT 1",params![id,w],|r|Ok(json!({"id":r.get::<_,String>(0)?,"state":r.get::<_,String>(1)?,"progress":r.get::<_,String>(2)?,"error":r.get::<_,String>(3)?,"suggestion_id":r.get::<_,Option<String>>(4)?,"provider":r.get::<_,String>(5)?,"model":r.get::<_,String>(6)?,"suggestion_state":r.get::<_,Option<String>>(7)?}))).optional()?;
            Ok(json!({"batch":batch}))
        }
        "distill.conversation.cancel" => {
            let batch = batch_id(c,r,w,id)?;
            let jobs = cancel_batches(c,&[batch.to_owned()])?;
            stop_jobs(root,&jobs)?;
            Ok(json!({"ok":true}))
        }
        "distill.conversation.retry" => {
            let batch = batch_id(c,r,w,id)?;
            let tx = c.unchecked_transaction()?;
            tx.execute("UPDATE distill_batches SET state='queued',progress='다시 정리 대기 중',error='',updated=?2 WHERE id=?1 AND state IN ('failed','limit') AND snapshot<>'{}'",params![batch,now()])?;
            let state: String = tx.query_row("SELECT state FROM distill_batches WHERE id=?1",[batch],|r|r.get(0))?;
            anyhow::ensure!(["queued","running","yielding"].contains(&state.as_str()),"실패하거나 한도에 도달한 정리만 다시 시도할 수 있어요");
            tx.commit()?; kick(root,c)?; Ok(json!({"batch_id":batch}))
        }
        _ => bail!("지원하지 않는 대화 정리 명령"),
    }
}

pub(super) fn fence(c: &Connection, id: &str, job: &Path) -> Result<()> {
    anyhow::ensure!(!job.join("cancelled").exists() && c.query_row("SELECT EXISTS(SELECT 1 FROM distill_batches WHERE id=?1 AND state='running' AND job=?2)",params![id,job.file_name().and_then(|x|x.to_str())],|r|r.get::<_,bool>(0))?,"정리가 취소되었습니다");
    Ok(())
}
pub(super) fn draft(root: &Path, job: &Path, c: &Connection, id: &str, w: &str, snapshot: &Value) -> Result<Value> {
    let plan=&snapshot["plan"];
    let provider=text(plan,"provider")?; let model=text(plan,"model")?; let effort=text(plan,"effort")?;
    let serialized=snapshot["source"].to_string();
    let parts=chunks(&serialized);
    let mut partials=Vec::new();
    let total=if parts.len()==1 {1} else {parts.len()+1};
    let routing=skills::routing(root)?;
    let call = |index: usize, input: Value, stage: &str| -> Result<Value> {
        fence(c,id,job)?;
        c.execute("UPDATE distill_batches SET progress=?2,updated=?3 WHERE id=?1 AND state='running'",params![id,format!("학습 노트 정리 {}/{} · {}",index+1,total,stage),now()])?;
        let prompt=format!("{}\n\n## REQUEST\n\n{}\n\n## INPUT\n\n```json\n{}\n```\n",text(plan,"skill")?,json!({"format":plan["format"],"supplement":stage=="final" && plan["supplement"]==true,"guidance":plan["guidance"],"stage":stage,"part":index+1,"call_count":total,"warnings":snapshot["source"]["warnings"]}),input);
        let deadline=Instant::now()+Duration::from_secs(60);
        let lock=loop { fence(c,id,job)?; match chat::ExecutionLock::acquire(root) {Ok(lock)=>break lock,Err(e) if Instant::now()>=deadline=>return Err(e),Err(_)=>thread::sleep(Duration::from_millis(100))} };
        skills::log_usage(root,"manual","learning-note",provider,model,id)?;
        let reply=providers::invoke(root,job,&job.join(format!("learning-call-{index}")),&providers::Call{provider,model:Some(model),effort,prompt:&prompt,schema:&plan["schema"],images:&[],timeout:Duration::from_secs(routing["timeouts_sec"]["distill"].as_u64().unwrap_or(300))})?;
        drop(lock);
        fence(c,id,job)?;
        anyhow::ensure!(reply.model==model,"공급자가 동의한 모델과 다른 모델로 응답했습니다");
        anyhow::ensure!(reply.result.as_object().is_some_and(|object| object.len()==2),"학습 노트 응답이 제목·본문 스키마와 다릅니다");
        let title=text(&reply.result,"title")?; let body=text(&reply.result,"body")?;
        anyhow::ensure!(!title.trim().is_empty() && !body.trim().is_empty(),"학습 노트 제목 또는 본문이 비어 있습니다");
        Ok(reply.result)
    };
    let mut note=if parts.len()==1 { call(0,json!({"source":snapshot["source"]}),"final")? } else {
        for (index,part) in parts.iter().enumerate() {
            partials.push(call(index,json!({"source_fragment":part,"fragment_index":index+1,"fragment_count":parts.len()}),"extract")?);
        }
        call(parts.len(),json!({"ordered_parts":partials}),"final")?
    };
    // Source limitations are always visible, even if the model omitted them.
    let warnings=snapshot["source"]["warnings"].as_array().cloned().unwrap_or_default();
    if !warnings.is_empty() {
        let body=note["body"].as_str().unwrap();
        note["body"]=json!(format!("{body}\n\n## 자료 확인 사항\n\n{}",warnings.iter().filter_map(Value::as_str).map(|s|format!("- {s}")).collect::<Vec<_>>().join("\n")));
    }
    let suggestion=uuid::Uuid::new_v4().to_string();
    let tx=c.unchecked_transaction()?;
    tx.execute("UPDATE distill_batches SET updated=updated WHERE id=?1",[id])?;
    fence(&tx,id,job)?;
    let turns=snapshot["source"]["turns"].as_array().context("저장된 대화가 없습니다")?;
    tx.execute("INSERT INTO suggestions(id,workspace,provider,model,skill,state,title,body,kind,turns,snapshot,signal,created,updated,batch_id) VALUES(?1,?2,?3,?4,?5,'draft',?6,?7,'learning',?8,?9,'conversation',?10,?10,?11)",params![suggestion,w,provider,model,plan["fingerprint"].as_str(),clean_title(text(&note,"title")?),text(&note,"body")?.trim(),json!(turns.iter().map(|t| &t["turn"]).collect::<Vec<_>>()).to_string(),json!(turns).to_string(),now(),id])?;
    tx.execute("INSERT OR IGNORE INTO suggestion_sources VALUES(?1,?2)",params![suggestion,snapshot["source"]["conversation_id"].as_str()])?;
    tx.execute("UPDATE distill_batches SET state='done',suggestion_id=?2,progress='학습 노트 초안 완성' WHERE id=?1",params![id,suggestion])?;
    tx.commit()?;
    let _=providers::mark_success(root,provider,job.file_name().and_then(|x|x.to_str()).unwrap_or(""));
    Ok(json!({"suggestion_id":suggestion,"drafts":1,"model":model}))
}

/// The database fence commits before a provider is signalled; late output cannot publish.
pub(super) fn cancel_batches(c: &Connection, ids: &[String]) -> Result<Vec<String>> {
    let tx=c.unchecked_transaction()?;
    let jobs=cancel_in(&tx,ids)?;
    tx.commit()?;
    Ok(jobs)
}
fn cancel_in(c: &Connection, ids: &[String]) -> Result<Vec<String>> {
    let mut jobs=Vec::new();
    for id in ids {
        c.execute("UPDATE turns SET distill='none' WHERE distill='queued' AND id IN (SELECT json_extract(value,'$.turn') FROM distill_batches b,json_each(b.snapshot,'$.entries') WHERE b.id=?1)",[id])?;
        c.execute("DELETE FROM learning_previews WHERE conversation=(SELECT conversation FROM distill_batches WHERE id=?1)",[id])?;
        c.execute("UPDATE distill_batches SET state='cancelled',snapshot='{}',progress='정리 취소됨',error='',updated=?2 WHERE id=?1",params![id,now()])?;
        if let Some(job)=c.query_row("SELECT job FROM distill_batches WHERE id=?1",[id],|r|r.get::<_,Option<String>>(0)).optional()?.flatten() {jobs.push(job);}
        c.execute("DELETE FROM suggestions WHERE state<>'registered' AND (batch_id=?1 OR id=(SELECT suggestion_id FROM distill_batches WHERE id=?1))",[id])?;
        c.execute("UPDATE suggestions SET snapshot='[]',turns='[]' WHERE state='registered' AND batch_id=?1",[id])?;
        c.execute("UPDATE distill_batches SET suggestion_id=NULL WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM suggestions WHERE id=distill_batches.suggestion_id)",[id])?;
    }
    Ok(jobs)
}
pub(crate) fn purge_job(root: &Path, job: &str) -> Result<()> {
    uuid::Uuid::parse_str(job)?;
    let dir=root.join("jobs").join(job);
    let request=std::fs::read(dir.join("request.json")).ok().and_then(|b|serde_json::from_slice::<Value>(&b).ok());
    let batch=request.as_ref().and_then(|r|r["batch_id"].as_str());
    // Retry attempts have separate job directories; their source/output copies have the same lifetime.
    let mut dirs=vec![dir];
    if let Some(batch)=batch {
        for entry in std::fs::read_dir(root.join("jobs"))? {
            let entry=entry?;
            if entry.file_name()==job || !entry.file_type()?.is_dir() {continue;}
            let matches=std::fs::read(entry.path().join("request.json")).ok().and_then(|b|serde_json::from_slice::<Value>(&b).ok()).is_some_and(|r|r["kind"]=="distill" && r["batch_id"]==batch);
            if matches {dirs.push(entry.path());}
        }
    }
    for dir in dirs {
        if !dir.exists() {continue;}
        for entry in std::fs::read_dir(&dir)? {
            let entry=entry?;
            let name=entry.file_name();
            if ["state.json","request.json","cancelled","worker.log","child.identity.json"].contains(&name.to_string_lossy().as_ref()) {continue;}
            if entry.file_type()?.is_dir() {std::fs::remove_dir_all(entry.path())?;} else {std::fs::remove_file(entry.path())?;}
        }
        // Provider diagnostics may contain source fragments.
        std::fs::write(dir.join("worker.log"),b"")?;
        if let Ok(bytes)=std::fs::read(dir.join("state.json")) {
            let mut state: Value=serde_json::from_slice(&bytes)?;
            state["state"]=json!("cancelled");state["error"]=json!("");state["events"]=json!([]);state["result"]=Value::Null;
            skills::write_json(&dir.join("state.json"),&state)?;
        }
    }
    Ok(())
}
pub(super) fn stop_jobs(root: &Path, jobs: &[String]) -> Result<()> {
    for job in jobs { providers::handle(root,&json!({"op":"analysis.cancel","id":job}))?; purge_job(root,job)?; }
    Ok(())
}
pub(crate) fn cancel_job(root: &Path, job: &str) -> Result<bool> {
    let c=chat::db(root)?;
    let ids=c.prepare("SELECT id FROM distill_batches WHERE job=?1 AND state IN ('queued','running','yielding','cancelled')")?.query_map([job],|r|r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    cancel_batches(&c,&ids)?;
    Ok(!ids.is_empty())
}
pub(crate) fn delete_conversation(root: &Path, c: &Connection, conversation: &str) -> Result<()> {
    let tx=c.unchecked_transaction()?;
    tx.execute("UPDATE conversations SET updated=updated WHERE id=?1",[conversation])?;
    let ids=tx.prepare("SELECT batch FROM distill_sources WHERE conversation=?1")?.query_map([conversation],|r|r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    let jobs=cancel_in(&tx,&ids)?;
    tx.execute("DELETE FROM suggestions WHERE state<>'registered' AND id IN (SELECT suggestion FROM suggestion_sources WHERE conversation=?1)",[conversation])?;
    tx.execute("UPDATE suggestions SET snapshot='[]',turns='[]' WHERE state='registered' AND id IN (SELECT suggestion FROM suggestion_sources WHERE conversation=?1)",[conversation])?;
    tx.execute("DELETE FROM learning_previews WHERE conversation=?1",[conversation])?;
    tx.execute("DELETE FROM turns WHERE conversation=?1",[conversation])?;
    tx.execute("DELETE FROM conversations WHERE id=?1",[conversation])?;
    tx.commit()?;
    stop_jobs(root,&jobs)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf8_chunks_cover_every_byte_in_order() {
        let input="한글 correction final answer 🐈".repeat(4000);
        let parts=chunks(&input);
        assert!(parts.len()>1);
        assert_eq!(parts.concat(),input);
        assert!(parts.iter().all(|p|p.len()<=CHUNK_BYTES));
    }
    #[test]
    fn yielded_work_recovers_without_reviving_an_explicit_cancellation() {
        for cancel in [false,true] {
            for interrupted in [false,true] {
                let dir=tempfile::tempdir().unwrap(); let root=dir.path();
                let c=chat::db(root).unwrap();
                let batch=uuid::Uuid::new_v4().to_string(); let job=uuid::Uuid::new_v4().to_string();
                let snapshot=json!({"entries":[{"turn":"source","answer":"보존할 근거"}]}).to_string();
                c.execute("INSERT INTO distill_batches(id,workspace,provider,state,automatic,snapshot,job,created,updated) VALUES(?1,'subject','codex','running',1,?2,?3,'now','now')",params![batch,snapshot,job]).unwrap();
                yield_job(root,&job).unwrap();
                assert!(fence(&c,&batch,&root.join("jobs").join(&job)).is_err(),"a yielded worker must not publish");
                if cancel {cancel_batches(&c,&[batch.clone()]).unwrap();}
                if interrupted {
                    // Recovery after the process that requested the yield exited.
                    let _lock=chat::ExecutionLock::acquire(root).unwrap();
                    kick(root,&c).unwrap();
                } else {
                    resume_job(root,&job).unwrap();
                }
                let (state,source):(String,String)=c.query_row("SELECT state,snapshot FROM distill_batches WHERE id=?1",[&batch],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
                assert_eq!(state,if cancel {"cancelled"} else {"queued"});
                assert_eq!(source,if cancel {"{}"} else {&snapshot});
            }
        }
    }
}
