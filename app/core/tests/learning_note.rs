//! Whole-conversation consent, actual worker execution, and source-lifetime integration.
mod common;
use common::{call, calls, request};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{fs, os::fd::AsRawFd, path::Path, time::{Duration, Instant}};

const PROVIDER: &str = r##"#!/usr/bin/env python3
import sys,json,os,time
root=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
a=sys.argv
if 'login' in a:
 print('Logged in using ChatGPT');sys.exit(0)
if 'app-server' in a:
 for line in sys.stdin:
  v=json.loads(line);m=v.get('method');i=v.get('id')
  if m=='initialize':r={}
  elif m=='model/list':
   e=[{'reasoningEffort':x} for x in ['low','medium','high']]
   r={'data':[{'model':n,'displayName':n,'isDefault':n=='gpt-6.1-sol','defaultReasoningEffort':'medium','supportedReasoningEfforts':e} for n in ['gpt-6.1-sol','gpt-6.1-terra','gpt-6-luna']]}
  elif m=='config/read':r={'config':{'mcp_servers':{},'default_permissions':'stology_chat','permissions':{'stology_chat':{'network':{'enabled':False}}},'features':{'skip_host_skill_discovery':True,'hooks':False,'plugins':False}}}
  else:continue
  print(json.dumps({'id':i,'result':r}),flush=True)
 sys.exit(0)
prompt=sys.stdin.read()
model=a[a.index('--model')+1]
out=a[a.index('--output-last-message')+1]
req=json.loads(prompt.split('## REQUEST\n\n',1)[1].split('\n\n## INPUT',1)[0])
inp=json.loads(prompt.rsplit('## INPUT\n\n```json\n',1)[1].rsplit('\n```',1)[0])
with open(os.path.join(root,'fake-calls.jsonl'),'a') as f:
 f.write(json.dumps({'model':model,'request':req,'input':inp},ensure_ascii=False)+'\n')
mode=open(os.path.join(root,'mode')).read() if os.path.exists(os.path.join(root,'mode')) else ''
if mode=='slow':
 open(os.path.join(root,'provider-ready'),'w').write('ready')
 deadline=time.monotonic()+4
 while not os.path.exists(os.path.join(root,'release')) and time.monotonic()<deadline:time.sleep(.01)
if mode=='limit':
 sys.stderr.write('You have hit your usage limit\n');sys.exit(1)
if mode=='invalid':result={'title':'   ','body':''}
elif mode=='malformed':
 open(out,'w').write('not-json');sys.exit(0)
elif req['stage']=='extract':result={'title':'중간 학습 근거','body':'질문의 순서와 각 부분의 근거를 보존한 중간 노트.'}
else:result={'title':'스택과 큐의 구별','body':'## 질문의 발전\n\n선입선출이라는 첫 추측을 검토하고, 최종 정정에 따라 스택은 후입선출임을 확립했다.\n\n## 최종 이해\n\n스택은 후입선출, 큐는 선입선출이다. 첨부 자료의 push/pop 예시가 이를 뒷받침한다.'}
if req['stage']=='final' and req['supplement'] and mode not in ['invalid','malformed']:
 result['body']+='\n\n## 추가 예시\n\n쌓인 접시처럼 마지막에 놓은 것을 먼저 꺼낸다.'
open(out,'w').write(json.dumps(result,ensure_ascii=False))
print(json.dumps({'type':'turn.completed','usage':{'input_tokens':120,'output_tokens':60}}))
"##;
fn fixture() -> (tempfile::TempDir,String,String) {
    let (dir,w)=common::fixture(PROVIDER);
    let id=call(dir.path(),json!({"op":"chat.get","workspace_id":w,"provider":"codex"}))["id"].as_str().unwrap().to_owned();
    (dir,w,id)
}
fn db(root: &Path) -> Connection {
    let c=Connection::open(root.join("chat.sqlite3")).unwrap();
    c.busy_timeout(Duration::from_secs(3)).unwrap(); c
}
fn turn(root: &Path, id: &str, question: &str, answer: &str, state: &str, context: Value, images: i64) -> String {
    let t=uuid::Uuid::new_v4().to_string();
    db(root).execute("INSERT INTO turns(id,conversation,run,user,answer,state,context,images,created) VALUES(?1,?2,'fixture',?3,?4,?5,?6,?7,'2026-12-01')",params![t,id,question,answer,state,context.to_string(),images]).unwrap(); t
}
fn op(w:&str,id:&str,name:&str)->Value {json!({"op":format!("distill.conversation.{name}"),"workspace_id":w,"conversation_id":id})}
fn preview(root:&Path,w:&str,id:&str)->Value {call(root,op(w,id,"preview"))}
fn start_request(w:&str,id:&str,p:&Value)->Value {
    let mut r=p.clone(); r["op"]=json!("distill.conversation.start");r["workspace_id"]=json!(w);r["conversation_id"]=json!(id);r
}
fn start(root:&Path,w:&str,id:&str,p:&Value)->String {call(root,start_request(w,id,p))["batch_id"].as_str().unwrap().to_owned()}
fn settle(root:&Path,w:&str,id:&str)->Value {
    let deadline=Instant::now()+Duration::from_secs(12);
    loop {
        let s=call(root,op(w,id,"status"))["batch"].clone();
        if !matches!(s["state"].as_str(),Some("queued"|"running")) {return s;}
        assert!(Instant::now()<deadline,"{s}"); std::thread::sleep(Duration::from_millis(30));
    }
}
fn wait_ready(root:&Path) {
    let deadline=Instant::now()+Duration::from_secs(5);
    while !root.join("provider-ready").exists() {assert!(Instant::now()<deadline);std::thread::sleep(Duration::from_millis(15));}
}
fn command(root:&Path,w:&str,id:&str,name:&str,batch:&str)->Value {
    let mut r=op(w,id,name);r["batch_id"]=json!(batch);request(root,r)
}
fn delete(root:&Path,w:&str,id:&str) {
    call(root,json!({"op":"chat.new","workspace_id":w,"conversation_id":id,"provider":"codex","disposition":"delete"}));
}
fn drafts(root:&Path,w:&str)->Vec<Value> {call(root,json!({"op":"distill.status","workspace_id":w}))["suggestions"].as_array().unwrap().clone()}
fn assert_purged(root:&Path,batch:&str) {
    let c=db(root);
    let (state,snapshot,job):(String,String,Option<String>)=c.query_row("SELECT state,snapshot,job FROM distill_batches WHERE id=?1",[batch],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(state,"cancelled");assert_eq!(snapshot,"{}");
    if let Some(job)=job {
        let dir=root.join("jobs").join(job);
        assert!(fs::read_dir(dir).unwrap().all(|e| !e.unwrap().file_type().unwrap().is_dir()),"generated call artifacts remain");
    }
}

#[test]
fn empty_running_stale_and_wrong_subject_requests_fail_without_calls() {
    let (dir,w,id)=fixture();let root=dir.path();
    assert_eq!(request(root,op(&w,&id,"preview"))["ok"],false);
    let t=turn(root,&id,"스택?","","running",Value::Null,0);
    assert_eq!(request(root,op(&w,&id,"preview"))["ok"],false);
    db(root).execute("UPDATE turns SET state='completed',answer='후입선출' WHERE id=?1",[t]).unwrap();
    let p=preview(root,&w,&id);
    let other=uuid::Uuid::new_v4().to_string();
    assert_eq!(request(root,start_request(&other,&id,&p))["ok"],false);
    let mut bad=start_request(&w,&id,&p);bad["model"]=json!("not-consented");
    assert_eq!(request(root,bad)["ok"],false);
    turn(root,&id,"정정?","최종 정정","completed",Value::Null,0);
    assert_eq!(request(root,start_request(&w,&id,&p))["ok"],false);
    let mut missing=op(&w,&id,"start");missing.as_object_mut().unwrap().remove("conversation_id");
    assert_eq!(request(root,missing)["ok"],false);
    assert!(calls(root).is_empty());
}

#[test]
fn all_questions_corrections_and_attachment_text_become_an_editable_registered_note() {
    let (dir,w,id)=fixture();let root=dir.path();
    turn(root,&id,"스택도 선입선출인가?","그렇게 생각할 수 있다.","completed",Value::Null,0);
    turn(root,&id,"그건 큐 아닌가?","정정: 스택은 후입선출, 큐는 선입선출이다.","completed",json!({"text":"push A; push B; pop B","doc":{"id":"material","title":"자료구조"}}),1);
    turn(root,&id,"예외는?","미완성 답변","interrupted",Value::Null,0);
    call(root,json!({"op":"ontology.guidance.set","workspace_id":w,"text":"정의와 반례를 구별"}));
    let mut p=preview(root,&w,&id);
    assert_eq!(p["turn_count"],3);assert_eq!(p["attachment_count"],1);assert_eq!(p["image_count"],1);
    assert_eq!(p["format"],"auto");assert_eq!(p["supplement"],false);
    assert_eq!(p["warnings"].as_array().unwrap().len(),2);
    p["format"]=json!("deep");p["guidance"]=json!("최종 정정을 우선");
    let batch=start(root,&w,&id,&p);
    let done=settle(root,&w,&id);assert_eq!(done["state"],"done","{done}");assert_eq!(done["id"],batch);
    assert_eq!(done["suggestion_state"],"draft");
    let made=calls(root);assert_eq!(made.len(),1);
    let turns=made[0]["input"]["source"]["turns"].as_array().unwrap();
    assert_eq!(turns[0]["question"],"스택도 선입선출인가?");assert_eq!(turns[1]["answer"],"정정: 스택은 후입선출, 큐는 선입선출이다.");
    assert_eq!(turns[1]["context"]["text"],"push A; push B; pop B");assert_eq!(turns[2]["state"],"interrupted");
    assert_eq!(made[0]["request"]["guidance"],"최종 정정을 우선");assert_eq!(made[0]["request"]["format"],"deep");
    let suggestion=done["suggestion_id"].as_str().unwrap();
    let draft=drafts(root,&w).into_iter().find(|s|s["id"]==suggestion).unwrap();
    assert!(draft["body"].as_str().unwrap().contains("스택은 후입선출"));
    assert!(draft["body"].as_str().unwrap().contains("이미지 원본"));
    assert!(draft["body"].as_str().unwrap().contains("완료되지 않은"));
    call(root,json!({"op":"distill.update","id":suggestion,"title":"수정한 스택 노트","body":"사용자가 확인한 최종 내용"}));
    let doc=call(root,json!({"op":"distill.register","id":suggestion}))["document"].clone();
    assert_eq!(doc["path"], "학습도우미 정리/학습 노트/수정한 스택 노트.md");
    assert_eq!(doc["body"],"사용자가 확인한 최종 내용");
    assert_eq!(call(root,op(&w,&id,"status"))["batch"]["suggestion_state"],"registered");
    let path=root.join("workspaces").join(&w).join("files").join(doc["path"].as_str().unwrap());
    assert!(fs::read_to_string(&path).unwrap().contains("사용자가 확인한 최종 내용"));
    let saved=preview(root,&w,&id);assert_eq!(saved["format"],"deep");assert_eq!(saved["guidance"],"최종 정정을 우선");
    delete(root,&w,&id);assert_purged(root,&batch);
    assert!(fs::read_to_string(path).unwrap().contains("사용자가 확인한 최종 내용"));
    assert_eq!(db(root).query_row("SELECT state FROM suggestions WHERE id=?1",[suggestion],|r|r.get::<_,String>(0)).unwrap(),"registered");
}

#[test]
fn long_input_covers_every_fragment_and_uses_the_consented_model_and_options() {
    let (dir,w,id)=fixture();let root=dir.path();
    turn(root,&id,"처음 질문",&format!("BEGIN {} END","한글 학습 근거. ".repeat(3000)),"completed",Value::Null,0);
    let mut p=preview(root,&w,&id);assert!(p["chunk_count"].as_u64().unwrap()>1);
    p["format"]=json!("practice");p["supplement"]=json!(true);
    call(root,json!({"op":"ai.settings.set","helper_model":{"stage":"distill","provider":"codex","model":"gpt-6-luna","effort":"low"}}));
    start(root,&w,&id,&p);let done=settle(root,&w,&id);assert_eq!(done["state"],"done","{done}");
    let made=calls(root);assert_eq!(made.len() as u64,p["call_count"].as_u64().unwrap());
    assert!(made.iter().all(|x|x["model"]==p["model"] && x["request"]["format"]=="practice"));
    assert!(made.iter().all(|x|x["request"]["supplement"]==(x["request"]["stage"]=="final")));
    let source=made.iter().filter_map(|x|x["input"]["source_fragment"].as_str()).collect::<String>();
    let source:Value=serde_json::from_str(&source).unwrap();
    assert_eq!(source["turns"][0]["answer"],format!("BEGIN {} END","한글 학습 근거. ".repeat(3000)));
    assert_eq!(made.last().unwrap()["input"]["ordered_parts"].as_array().unwrap().len() as u64,p["chunk_count"].as_u64().unwrap());
    assert!(drafts(root,&w)[0]["body"].as_str().unwrap().contains("## 추가 예시"));
    let w2=call(root,json!({"op":"workspace.create","name":"독립 과목"}))["id"].as_str().unwrap().to_owned();
    let id2=call(root,json!({"op":"chat.get","workspace_id":w2,"provider":"codex"}))["id"].as_str().unwrap().to_owned();
    turn(root,&id2,"다른 과목","다른 근거","completed",Value::Null,0);
    let other=preview(root,&w2,&id2);assert_eq!(other["format"],"auto");assert_eq!(other["supplement"],false);assert_eq!(other["guidance"],"");
    assert!(drafts(root,&w2).is_empty());
}

#[test]
fn invalid_and_limit_outputs_fail_and_retry_the_same_frozen_plan() {
    for mode in ["invalid","malformed","limit"] {
        let (dir,w,id)=fixture();let root=dir.path();
        turn(root,&id,"스택?","스택은 후입선출","completed",Value::Null,0);
        fs::write(root.join("mode"),mode).unwrap();
        let p=preview(root,&w,&id);let batch=start(root,&w,&id,&p);
        let failed=settle(root,&w,&id);assert_eq!(failed["state"],if mode=="limit" {"limit"} else {"failed"},"{failed}");
        assert!(!failed["error"].as_str().unwrap().is_empty());assert!(drafts(root,&w).is_empty());
        fs::write(root.join("mode"),"").unwrap();
        turn(root,&id,"새로운 질문","retry에는 포함되면 안 됨","completed",Value::Null,0);
        let lock=fs::OpenOptions::new().create(true).truncate(false).write(true).open(root.join("ai-execution.lock")).unwrap();
        assert_eq!(unsafe {libc::flock(lock.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)},0);
        assert_eq!(command(root,&w,&id,"retry",&batch)["result"]["batch_id"],batch);
        assert_eq!(command(root,&w,&id,"retry",&batch)["result"]["batch_id"],batch);
        drop(lock);
        let done=settle(root,&w,&id);assert_eq!(done["state"],"done","{done}");
        let made=calls(root);assert_eq!(made.len(),2);assert_eq!(made[0]["input"],made[1]["input"]);assert_eq!(made[0]["model"],made[1]["model"]);
        assert_eq!(drafts(root,&w).len(),1);
        delete(root,&w,&id);assert_purged(root,&batch);
        for entry in fs::read_dir(root.join("jobs")).unwrap() {
            let path=entry.unwrap().path();
            assert!(fs::read_dir(path).unwrap().all(|e|!e.unwrap().file_type().unwrap().is_dir()));
        }
    }
}

#[test]
fn queued_and_running_cancellation_are_terminal_and_purge_artifacts() {
    for queued in [true,false] {
        let (dir,w,id)=fixture();let root=dir.path();
        turn(root,&id,"취소할 질문","남기면 안 되는 근거","completed",Value::Null,0);
        let p=preview(root,&w,&id);
        let lock=fs::OpenOptions::new().create(true).truncate(false).write(true).open(root.join("ai-execution.lock")).unwrap();
        if queued {assert_eq!(unsafe {libc::flock(lock.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)},0);} else {fs::write(root.join("mode"),"slow").unwrap();}
        let batch=start(root,&w,&id,&p);
        if !queued {wait_ready(root);}
        assert_eq!(request(root,start_request(&w,&id,&p))["ok"],false,"duplicate request must not queue");
        assert_eq!(command(root,&w,&id,"cancel",&batch)["ok"],true);
        drop(lock);fs::write(root.join("release"),"").unwrap();
        assert_eq!(settle(root,&w,&id)["state"],"cancelled");
        assert_eq!(command(root,&w,&id,"retry",&batch)["ok"],false);
        assert!(drafts(root,&w).is_empty());assert_purged(root,&batch);
        assert_eq!(calls(root).len(),if queued {0} else {1});
    }
}

#[test]
fn deleting_running_or_finished_conversations_removes_unregistered_notes_without_generation() {
    for running in [true,false] {
        let (dir,w,id)=fixture();let root=dir.path();
        turn(root,&id,"삭제할 대화","삭제할 원본","completed",Value::Null,0);
        if running {fs::write(root.join("mode"),"slow").unwrap();}
        let p=preview(root,&w,&id);let batch=start(root,&w,&id,&p);
        let suggestion=if running {wait_ready(root);None} else {Some(settle(root,&w,&id)["suggestion_id"].as_str().unwrap().to_owned())};
        delete(root,&w,&id);fs::write(root.join("release"),"").unwrap();
        assert_purged(root,&batch);assert!(drafts(root,&w).is_empty());
        assert_eq!(command(root,&w,&id,"retry",&batch)["ok"],false);
        if let Some(s)=suggestion {assert_eq!(request(root,json!({"op":"distill.update","id":s,"title":"late","body":"late autosave"}))["ok"],false);}
        assert_eq!(calls(root).len(),1,"deletion must never generate a note");
    }
}

#[test]
fn migrated_legacy_snapshots_delete_with_their_source_not_the_current_conversation() {
    let (dir,w,id)=fixture();let root=dir.path();
    let t=turn(root,&id,"기존 선택 답변","기존 초안 근거","completed",Value::Null,0);
    let active=call(root,json!({"op":"chat.new","workspace_id":w,"provider":"codex"}))["id"].as_str().unwrap().to_owned();
    turn(root,&active,"현재 대화","보존할 답변","completed",Value::Null,0);
    let c=db(root);let suggestion=uuid::Uuid::new_v4().to_string();let batch=uuid::Uuid::new_v4().to_string();
    c.execute("INSERT INTO suggestions(id,workspace,provider,state,title,body,turns,snapshot,created,updated) VALUES(?1,?2,'codex','draft','기존 초안','기존 본문',?3,?4,'old','old')",params![suggestion,w,json!([t]).to_string(),json!([{"turn":t,"answer":"기존 초안 근거"}]).to_string()]).unwrap();
    c.execute("INSERT INTO distill_batches(id,workspace,provider,state,automatic,snapshot,created,updated) VALUES(?1,?2,'codex','done',0,?3,'old','old')",params![batch,w,json!({"entries":[{"turn":t,"answer":"기존 초안 근거"}]}).to_string()]).unwrap();
    // Simulate rows that predate provenance metadata; opening the core must backfill without losing them.
    c.execute_batch("DELETE FROM suggestion_sources; DELETE FROM distill_sources; DELETE FROM preferences WHERE key='learning.provenance.v1';").unwrap();
    drop(c);
    delete(root,&w,&id);
    assert_purged(root,&batch);assert!(drafts(root,&w).is_empty());
    let current=call(root,json!({"op":"chat.get","workspace_id":w,"provider":"codex"}));
    assert_eq!(current["id"],active);assert_eq!(current["turns"][0]["answer"],"보존할 답변");
    assert!(calls(root).is_empty());
}
