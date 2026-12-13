//! Oral interview against a fake Codex CLI: materials in, one question at a time, a draft out.
mod common;
use common::{call, calls, request};
use serde_json::{json, Value};
use std::{fs, path::Path};

const PROVIDER: &str = r##"#!/usr/bin/env python3
import sys,json,os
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
out=a[a.index('--output-last-message')+1]
req=json.loads(prompt.split('## REQUEST\n\n',1)[1].split('\n\n## INPUT',1)[0])
inp=json.loads(prompt.rsplit('## INPUT\n\n```json\n',1)[1].rsplit('\n```',1)[0])
report='# 구술 면접 결과' in prompt
delivery='# 구술 면접 말하기 점검' in prompt
with open(os.path.join(root,'fake-calls.jsonl'),'a') as f:
 f.write(json.dumps({'report':report,'delivery':delivery,'request':req,'input':inp},ensure_ascii=False)+'\n')
if delivery:
 result={'summary':'결론부터 말했어요.','habits':[],
  'answers':[{'number':a['number'],'structure':'conclusion_first','note':'첫 문장이 답이었어요.','rewrite':''} for a in inp['answers']]}
elif report:
 result={'title':'세포 호흡 구술 점검','summary':'미토콘드리아의 역할은 설명했어요. 전자전달계를 다시 보세요.',
  'concepts':[{'name':'미토콘드리아','questions':[1],'status':'explained','note':'역할을 정확히 말했어요.','material':'세포와 에너지','quote':'ATP를 생성하는 세포 소기관이다'},
   {'name':'ATP 저장','questions':[2],'status':'partial','note':'저장 형태가 흐렸어요.','material':'세포와 에너지','quote':'지어낸 문장'},
   {'name':'전자전달계','questions':[],'status':'missing','note':'묻지 않은 개념','material':'세포와 에너지','quote':''}],
  'not_covered':['전자전달계'],
  'misconceptions':[{'said':'엽록체가 ATP를 만든다','correction':'세포 호흡은 미토콘드리아에서 일어난다','material':'세포와 에너지','quote':'엽록체와 미토콘드리아는 같은 소기관이 아니다'}],
  'review_questions':['전자전달계는 어디에서 일어나나요?']}
elif len(inp['transcript'])>=2:
 result={'question':'','concept':'','kind':'new','done':True}
else:
 kind='follow_up' if inp['transcript'] else 'new'
 result={'question':'미토콘드리아가 하는 일을 설명해 보세요' if not inp['transcript'] else '그 에너지는 어떤 형태로 저장되나요?','concept':'세포 호흡','kind':kind,'done':False}
open(out,'w').write(json.dumps(result,ensure_ascii=False))
print(json.dumps({'type':'turn.completed','usage':{'input_tokens':120,'output_tokens':60}}))
"##;

fn import(root: &Path, w: &str, name: &str, body: &str) -> String {
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    let p = src.join(name);
    fs::write(&p, body).unwrap();
    call(root, json!({"op":"material.import","workspace_id":w,"path":p}))["id"].as_str().unwrap().to_owned()
}

#[test]
fn an_interview_asks_one_question_at_a_time_and_ends_in_a_verified_draft() {
    let (dir, w) = common::fixture(PROVIDER);
    let root = dir.path();
    let cell = import(root, &w, "세포와 에너지.md", "# 세포와 에너지\n\n미토콘드리아는 세포 호흡을 통해 ATP를 생성하는 세포 소기관이다. 엽록체와 미토콘드리아는 같은 소기관이 아니다.");
    let enzyme = import(root, &w, "효소.md", "효소는 활성화 에너지를 낮춘다.");
    let s = call(root, json!({"op":"interview.start","workspace_id":w,"material_ids":[cell,enzyme]}));
    let id = s["id"].as_str().unwrap().to_owned();
    assert_eq!(s["materials"].as_array().unwrap().len(), 2);
    assert!(s["materials"][0].get("text").is_none(), "material text stays in the engine");
    assert!(calls(root).is_empty(), "starting reads materials on this Mac only");

    let s = call(root, json!({"op":"interview.ask","id":id}));
    assert_eq!(s["waiting_answer"], true);
    assert_eq!(s["transcript"][0]["question"], "미토콘드리아가 하는 일을 설명해 보세요");
    let sent = calls(root);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["input"]["materials"][0]["title"], "세포와 에너지");
    assert!(sent[0]["input"]["materials"][1]["text"].as_str().unwrap().contains("활성화 에너지"));
    assert_eq!(sent[0]["request"]["remaining_questions"], 8);

    // A second question cannot be asked before answering.
    assert_eq!(request(root, json!({"op":"interview.ask","id":id}))["ok"], false);
    call(root, json!({"op":"interview.answer","id":id,"answer":"ATP를 만들어요"}));
    let s = call(root, json!({"op":"interview.ask","id":id}));
    assert_eq!(s["transcript"][1]["kind"], "follow_up");
    assert_eq!(calls(root)[1]["input"]["transcript"][0]["answer"], "ATP를 만들어요");
    let spoken = json!({"text":"엽록체가 ATP를 만들어요","seconds":3.5,"pauses":1});
    call(root, json!({"op":"interview.answer","id":id,"answer":"엽록체가 ATP를 만들어요","speech":spoken}));
    let s = call(root, json!({"op":"interview.ask","id":id}));
    assert_eq!(s["complete"], true, "the provider said every concept was covered");
    assert_eq!(s["waiting_answer"], false);

    let done = call(root, json!({"op":"interview.finish","id":id}));
    let suggestion = done["suggestion_id"].as_str().unwrap();
    let c = rusqlite::Connection::open(root.join("chat.sqlite3")).unwrap();
    let (title, body, signal, state): (String, String, String, String) = c
        .query_row("SELECT title,body,signal,state FROM suggestions WHERE id=?1", [suggestion], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap();
    assert_eq!((title.as_str(), signal.as_str(), state.as_str()), ("세포 호흡 구술 점검", "interview", "draft"));
    assert!(body.contains("> ATP를 생성하는 세포 소기관이다 — 세포와 에너지"), "{body}");
    assert!(body.contains("근거 문장을 확인하지 못했어요"), "an invented quote is not shown as evidence");
    assert!(body.contains("## 바로잡을 내용"));
    assert!(body.contains("**질문 2.** 그 에너지는 어떤 형태로 저장되나요? (말로 답함)"));
    // Only asked concepts are judged; the rest is named once without judgment.
    assert!(body.contains("- **ATP 저장** (질문 2)"), "{body}");
    assert!(!body.contains("묻지 않은 개념"));
    assert!(body.contains("이번 면접에서 다루지 않은 주제: 전자전달계"));
    let sent = calls(root);
    let report = sent.iter().find(|c| c["report"] == true).unwrap();
    assert_eq!(report["input"]["transcript"][1]["kind"], "follow_up");
    assert_eq!(report["input"]["transcript"][1]["number"], 2);
    // The spoken answer alone goes to the speaking review, with pace measured by code.
    let review = sent.iter().find(|c| c["delivery"] == true).unwrap();
    assert_eq!(review["input"]["answers"].as_array().unwrap().len(), 1);
    assert_eq!(review["input"]["answers"][0]["number"], 2);
    assert_eq!(review["input"]["answers"][0]["metrics"]["long_pauses"], 1);
    assert!(body.contains("## 말하기 점검") && body.contains("- **질문 2** · 결론 먼저 — 첫 문장이 답이었어요."));
    let source: String = c.query_row("SELECT source FROM interviews WHERE id=?1", [&id], |r| r.get(0)).unwrap();
    assert_eq!(source, "[]", "copied material text is dropped once the draft exists");
    // Finishing again returns the same draft without another call.
    let before = calls(root).len();
    assert_eq!(call(root, json!({"op":"interview.finish","id":id}))["suggestion_id"], suggestion);
    let saved = call(root, json!({"op":"distill.register","id":suggestion}));
    assert_eq!(saved["document"]["path"], "학습도우미 정리/구술 면접/세포 호흡 구술 점검.md");
    assert_eq!(calls(root).len(), before);
    assert_eq!(request(root, json!({"op":"interview.answer","id":id,"answer":"더"}))["ok"], false);
}

#[test]
fn materials_from_another_subject_or_without_text_are_refused() {
    let (dir, w) = common::fixture(PROVIDER);
    let root = dir.path();
    let other = call(root, json!({"op":"workspace.create","name":"다른 과목"}))["id"].as_str().unwrap().to_owned();
    let mine = import(root, &w, "내 자료.md", "효소는 활성화 에너지를 낮춘다.");
    let theirs = import(root, &other, "남의 자료.md", "산화와 환원");
    let refused = request(root, json!({"op":"interview.start","workspace_id":w,"material_ids":[mine,theirs]}));
    assert_eq!(refused["ok"], false);
    let blank = import(root, &w, "빈 자료.md", "\n\n");
    let refused = request(root, json!({"op":"interview.start","workspace_id":w,"material_ids":[blank]}));
    assert!(refused["error"].as_str().unwrap().contains("읽을 수 있는 글이 없어요"));
    let none: Vec<Value> = Vec::new();
    assert_eq!(request(root, json!({"op":"interview.start","workspace_id":w,"material_ids":none}))["ok"], false);
}

#[test]
fn an_interview_without_answers_cannot_make_a_result_and_can_be_left() {
    let (dir, w) = common::fixture(PROVIDER);
    let root = dir.path();
    let m = import(root, &w, "자료.md", "효소는 활성화 에너지를 낮춘다.");
    let id = call(root, json!({"op":"interview.start","workspace_id":w,"material_ids":[m]}))["id"].as_str().unwrap().to_owned();
    call(root, json!({"op":"interview.ask","id":id}));
    let refused = request(root, json!({"op":"interview.finish","id":id}));
    assert!(refused["error"].as_str().unwrap().contains("답한 질문이 없어"));
    call(root, json!({"op":"interview.cancel","id":id}));
    assert_eq!(call(root, json!({"op":"interview.get","id":id}))["state"], "cancelled");
    // Starting again in the subject retires nothing new but works.
    let again = call(root, json!({"op":"interview.start","workspace_id":w,"material_ids":[m]}));
    assert_eq!(again["state"], "active");
}

#[test]
fn a_result_being_made_survives_a_new_interview_and_can_be_cancelled() {
    let (dir, w) = common::fixture(PROVIDER);
    let root = dir.path();
    let m = import(root, &w, "자료.md", "미토콘드리아는 세포 호흡을 통해 ATP를 생성하는 세포 소기관이다.");
    let first = call(root, json!({"op":"interview.start","workspace_id":w,"material_ids":[m]}))["id"].as_str().unwrap().to_owned();
    call(root, json!({"op":"interview.ask","id":first}));
    call(root, json!({"op":"interview.answer","id":first,"answer":"ATP를 만들어요"}));
    // The screen has handed the result over to the background, as `interview.finish` does first.
    let c = rusqlite::Connection::open(root.join("chat.sqlite3")).unwrap();
    c.execute("UPDATE interviews SET state='finishing' WHERE id=?1", [&first]).unwrap();
    let second = call(root, json!({"op":"interview.start","workspace_id":w,"material_ids":[m]}))["id"].as_str().unwrap().to_owned();
    assert_eq!(call(root, json!({"op":"interview.get","id":first}))["state"], "finishing");
    assert_eq!(request(root, json!({"op":"interview.ask","id":first}))["ok"], false, "no more questions once finishing");
    let done = call(root, json!({"op":"interview.finish","id":first}));
    assert!(done["suggestion_id"].is_string());
    assert_eq!(done["session"]["state"], "finished");

    // A failed result can be dropped from the corner card.
    call(root, json!({"op":"interview.ask","id":second}));
    call(root, json!({"op":"interview.answer","id":second,"answer":"ATP"}));
    c.execute("UPDATE interviews SET state='finishing' WHERE id=?1", [&second]).unwrap();
    call(root, json!({"op":"interview.cancel","id":second}));
    assert_eq!(call(root, json!({"op":"interview.get","id":second}))["state"], "cancelled");
    assert_eq!(request(root, json!({"op":"interview.finish","id":second}))["ok"], false);

    // One cut off by quitting the app long ago is retired when the next interview starts.
    let third = call(root, json!({"op":"interview.start","workspace_id":w,"material_ids":[m]}))["id"].as_str().unwrap().to_owned();
    c.execute("UPDATE interviews SET state='finishing',updated='2000-01-01T00:00:00+00:00' WHERE id=?1", [&third]).unwrap();
    call(root, json!({"op":"interview.start","workspace_id":w,"material_ids":[m]}));
    let (state, source): (String, String) = c.query_row("SELECT state,source FROM interviews WHERE id=?1", [&third], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((state.as_str(), source.as_str()), ("abandoned", "[]"));
}
