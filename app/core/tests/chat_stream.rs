use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};
fn fixture() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("runtime/bin");
    fs::create_dir_all(&bin).unwrap();
    let p = bin.join("codex");
    fs::write(&p,r##"#!/usr/bin/env python3
import sys,json,pathlib
if '--version' in sys.argv:
 print('codex-cli 0.171.0');sys.exit(0)
if 'login' in sys.argv:
 print('Logged in using ChatGPT');sys.exit(0)
for line in sys.stdin:
 v=json.loads(line);m=v.get('method');i=v.get('id')
 if m=='initialize':r={}
 elif m=='model/list':r={'data':[{'model':'gpt-6.1-terra','displayName':'GPT-6.1 Terra','isDefault':True,'defaultReasoningEffort':'medium','supportedReasoningEfforts':[{'reasoningEffort':'medium'},{'reasoningEffort':'high'}]}]}
 elif m=='config/read':
  web='live' if 'web_search="live"' in sys.argv else 'disabled'
  if (pathlib.Path(__file__).parents[2]/'blocked-web').exists():web='disabled'
  r={'config':{'web_search':web,'mcp_servers':{},'default_permissions':'stology_chat','permissions':{'stology_chat':{'network':{'enabled':False}}},'features':{'skip_host_skill_discovery':True,'hooks':False,'plugins':False}}}
 elif m in ['thread/start','thread/resume']:
  assert v['params']['model']=='gpt-6.1-terra'
  mode=v['params']['config']['web_search']
  assert mode=='live' and 'web_search="live"' in sys.argv
  assert 'permissions.stology_chat.network.enabled=false' in sys.argv
  assert v['params']['approvalPolicy']=='never' and 'shell_tool' in sys.argv
  assert 'public page' in v['params']['developerInstructions']
  if v['params'].get('threadId')=='missing':
   print(json.dumps({'id':i,'error':{'message':'thread not found'}}),flush=True);continue
  r={'thread':{'id':'fixture-session'}}
 elif m=='turn/start':
  assert v['params']['model']=='gpt-6.1-terra'
  if v['params']['input'][0]['type']=='text':
   assert v['params']['input'][0]['text'].startswith('https://example.org/notes')
   for step in ['started','started','completed','completed']:
    print(json.dumps({'method':'item/'+step,'params':{'item':{'type':'webSearch'}}}),flush=True)
   print(json.dumps({'method':'item/agentMessage/delta','params':{'delta':mode}}),flush=True)
   print(json.dumps({'method':'turn/completed','params':{'turn':{'status':'completed'}}}),flush=True)
   continue
  assert v['params']['effort']=='high'
  assert [x['type'] for x in v['params']['input']]==['image','text']
  assert v['params']['input'][0]['url']=='data:image/png;base64,iVBORw0KGgo='
  print(json.dumps({'id':i,'result':{'turn':{'id':'provider-turn'}}}),flush=True)
  print(json.dumps({'method':'item/agentMessage/delta','params':{'delta':'partial response'}}),flush=True)
  continue
 elif m=='turn/interrupt':
  print(json.dumps({'method':'turn/completed','params':{'turn':{'status':'interrupted'}}}),flush=True);continue
 else:continue
 print(json.dumps({'id':i,'result':r}),flush=True)
"##).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    (dir, uuid::Uuid::new_v4().to_string())
}
#[test]
fn stream_preserves_partial_answer_on_cancel_and_blocks_analysis() {
    let (dir, ws) = fixture();
    let mut p = Command::new(env!("CARGO_BIN_EXE_stology-core"))
        .args(["--root", dir.path().to_str().unwrap(), "--chat-stream"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = p.stdin.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"workspace_id":ws,"provider":"codex","model":"gpt-6.1-terra","effort":"high","text":"test","images":[{"mime":"image/png","data":"iVBORw0KGgo="}]})
    )
    .unwrap();
    input.flush().unwrap();
    let mut events = Vec::new();
    for line in BufReader::new(p.stdout.take().unwrap()).lines() {
        let e: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let kind = e["event"].as_str().unwrap().to_string();
        events.push(e);
        if kind == "text_delta" {
            let blocked = stology_core::providers::handle(
                dir.path(),
                &json!({"op":"provider.install","provider":"codex"}),
            );
            assert!(blocked.is_err());
            writeln!(input, "{{\"op\":\"stop\"}}").unwrap();
            input.flush().unwrap();
        }
        if ["completed", "interrupted", "failed"].contains(&kind.as_str()) {
            break;
        }
    }
    assert_eq!(events.first().unwrap()["event"], "accepted");
    assert_eq!(events.last().unwrap()["event"], "interrupted");
    assert_eq!(events.last().unwrap()["answer"], "partial response");
    drop(input);
    assert!(p.wait().unwrap().success());
    let state = stology_core::dispatch(
        dir.path(),
        &json!({"op":"chat.get","workspace_id":ws,"provider":"codex"}),
    )
    .unwrap();
    assert_eq!(state["turns"][0]["state"], "interrupted");
    assert_eq!(state["turns"][0]["model"], "gpt-6.1-terra");
    assert_eq!(state["turns"][0]["effort"], "high");
    assert_eq!(state["turns"][0]["images"], 1);
    assert_eq!(state["session_id"], "fixture-session");
    assert!(events
        .windows(2)
        .all(|w| w[0]["sequence"].as_u64() < w[1]["sequence"].as_u64()));
}
#[test]
fn missing_session_fails_without_silent_replacement() {
    let (dir, ws) = fixture();
    stology_core::dispatch(
        dir.path(),
        &json!({"op":"chat.get","workspace_id":ws,"provider":"codex"}),
    )
    .unwrap();
    let c = rusqlite::Connection::open(dir.path().join("chat.sqlite3")).unwrap();
    c.execute("UPDATE conversations SET session='missing'", [])
        .unwrap();
    let mut p = Command::new(env!("CARGO_BIN_EXE_stology-core"))
        .args(["--root", dir.path().to_str().unwrap(), "--chat-stream"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = p.stdin.take().unwrap();
    writeln!(
        input,
        "{}",
        json!({"workspace_id":ws,"provider":"codex","text":"test"})
    )
    .unwrap();
    input.flush().unwrap();
    let mut last = Value::Null;
    for line in BufReader::new(p.stdout.take().unwrap()).lines() {
        last = serde_json::from_str(&line.unwrap()).unwrap();
        if last["event"] == "failed" {
            break;
        }
    }
    assert_eq!(last["event"], "failed");
    drop(input);
    p.wait().unwrap();
    let v = stology_core::dispatch(
        dir.path(),
        &json!({"op":"chat.get","workspace_id":ws,"provider":"codex"}),
    )
    .unwrap();
    assert_eq!(v["needs_new"], true);
    assert_eq!(v["session_id"], "missing");
}

#[test]
fn catalog_and_model_preferences_survive_reopening_and_provider_switch() {
    let (dir, _) = fixture();
    let call = |v| stology_core::dispatch(dir.path(), &v).unwrap();
    let catalog = call(json!({"op":"chat.models","provider":"codex"}));
    assert_eq!(catalog["models"][0]["id"], "gpt-6.1-terra");
    call(json!({"op":"chat.preferences","provider":"codex","model":"gpt-6.1-terra"}));
    call(json!({"op":"chat.preferences","provider":"claude","model":"sonnet"}));
    let prefs = call(json!({"op":"chat.preferences","provider":"codex"}));
    assert_eq!(prefs["models"]["codex"], "gpt-6.1-terra");
    assert_eq!(prefs["models"]["claude"], "sonnet");
    assert!(stology_core::dispatch(dir.path(), &json!({"op":"chat.preferences","provider":"claude","model":"gpt-6.1-terra"})).is_err());
    assert_eq!(call(json!({"op":"chat.preferences"}))["models"]["claude"], "sonnet");
}

fn claude_fixture() -> (tempfile::TempDir, String) {
    let (dir, ws) = fixture();
    let path = dir.path().join("runtime/bin/claude");
    fs::write(&path, r##"#!/usr/bin/env python3
import sys,json,pathlib
if 'auth' in sys.argv:
 print(json.dumps({'loggedIn':True,'authMethod':'claude.ai'}));sys.exit(0)
if '--version' in sys.argv:
 print('fixture');sys.exit(0)
models=[
 {'value':'default','resolvedModel':'claude-opus-5-5','displayName':'Default','supportedEffortLevels':['low','medium','high','xhigh','max']},
 {'value':'opus','resolvedModel':'claude-opus-5-5','displayName':'Opus 5.5','supportedEffortLevels':['low','medium','high','xhigh','max']},
 {'value':'claude-opus-4-6','resolvedModel':'claude-opus-4-6','displayName':'Opus 4.6','supportedEffortLevels':['low','medium','high','max']},
 {'value':'claude-haiku-4-5-20251001','displayName':'Haiku 4.5'}]
for line in sys.stdin:
 v=json.loads(line)
 if v['type']=='control_request':
  assert '--no-session-persistence' in sys.argv
  assert sys.argv[sys.argv.index('--tools')+1]=='' and '--allowedTools' not in sys.argv
  print(json.dumps({'type':'control_response','response':{'request_id':v['request_id'],'subtype':'success','response':{'models':models}}}),flush=True)
 elif v['type']=='user':
  with (pathlib.Path(__file__).parents[2]/'invocations.jsonl').open('a') as f:f.write(json.dumps(sys.argv[1:])+'\n')
  tools=sys.argv[sys.argv.index('--tools')+1]
  assert '--restricted' in sys.argv and '--safe-mode' in sys.argv
  assert '--strict-mcp-config' in sys.argv and '--no-chrome' in sys.argv
  assert tools==sys.argv[sys.argv.index('--allowedTools')+1]=='WebSearch,WebFetch'
  reported=tools.split(',')
  if (pathlib.Path(__file__).parents[2]/'extra-tool').exists():reported.append('Read')
  print(json.dumps({'type':'system','subtype':'init','tools':reported,'session_id':'claude-fixture'}),flush=True)
  if (pathlib.Path(__file__).parents[2]/'search-first').exists():
   for name in ['WebSearch','WebFetch']:
    print(json.dumps({'type':'stream_event','event':{'type':'content_block_start','content_block':{'type':'tool_use','name':name}}}),flush=True)
   print(json.dumps({'type':'user','message':{'content':[{'type':'tool_result'},{'type':'tool_result'}]}}),flush=True)
  print(json.dumps({'type':'stream_event','event':{'delta':{'type':'text_delta','text':'fixture answer'}}}),flush=True)
  print(json.dumps({'type':'result','is_error':False}),flush=True)
"##).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    (dir, ws)
}
fn run_claude(root: &std::path::Path, ws: &str, model: &str, effort: &str) -> Vec<Value> {
    stream(root, json!({"workspace_id":ws,"provider":"claude","model":model,"effort":effort,"text":"fixture"}))
}
fn stream(root: &std::path::Path, request: Value) -> Vec<Value> {
    let mut p = Command::new(env!("CARGO_BIN_EXE_stology-core"))
        .args(["--root",root.to_str().unwrap(),"--chat-stream"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = p.stdin.take().unwrap();
    writeln!(input, "{request}").unwrap();
    input.flush().unwrap();
    let mut events = Vec::new();
    for line in BufReader::new(p.stdout.take().unwrap()).lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let done = ["failed","completed"].contains(&v["event"].as_str().unwrap_or(""));
        events.push(v);
        if done { break; }
    }
    drop(input);p.wait().unwrap();events
}
#[test]
fn claude_versions_effort_and_resume_reach_cli_and_turn_storage() {
    let (dir, ws) = claude_fixture();
    let catalog = stology_core::dispatch(dir.path(), &json!({"op":"chat.models","provider":"claude"})).unwrap();
    let items = catalog["models"].as_array().unwrap();
    assert!(items.iter().any(|m|m["id"]=="claude-opus-5-5" && m["label"]=="Opus 5.5"));
    assert!(items.iter().any(|m|m["id"]=="claude-opus-4-6"));
    assert!(items.iter().any(|m|m["id"]=="opus" && m["resolved_model"]=="claude-opus-5-5"));
    for (model, effort) in [("claude-opus-4-6","high"),("claude-opus-5-5","xhigh"),("claude-opus-5-5","")] {
        let events = run_claude(dir.path(), &ws, model, effort);
        assert_eq!(events.last().unwrap()["event"],"completed", "{events:?}");
        assert_eq!(events[0]["model"], model);
        assert_eq!(events[0]["effort"], effort);
    }
    let invocations: Vec<Vec<String>> = fs::read_to_string(dir.path().join("invocations.jsonl")).unwrap().lines().map(|l|serde_json::from_str(l).unwrap()).collect();
    assert!(invocations[0].windows(2).any(|a|a==["--model","claude-opus-4-6"]));
    assert!(invocations[0].windows(2).any(|a|a==["--effort","high"]));
    assert!(!invocations[0].contains(&"--resume".into()));
    assert!(invocations[1].windows(2).any(|a|a==["--resume","claude-fixture"]));
    assert!(invocations[1].windows(2).any(|a|a==["--effort","xhigh"]));
    assert!(!invocations[2].contains(&"--effort".into()));
    let state = stology_core::dispatch(dir.path(), &json!({"op":"chat.get","workspace_id":ws,"provider":"claude"})).unwrap();
    assert_eq!(state["turns"][0]["model"],"claude-opus-4-6");
    assert_eq!(state["turns"][0]["effort"],"high");
    assert_eq!(state["turns"][1]["effort"],"xhigh");
    assert_eq!(state["turns"][2]["effort"],"");
}
#[test]
fn unsupported_effort_is_rejected_before_inference_and_preferences_are_per_model() {
    let (dir, ws) = claude_fixture();
    for (model, effort) in [("claude-opus-4-6","xhigh"),("claude-haiku-4-5-20251001","high")] {
        let events=run_claude(dir.path(),&ws,model,effort);
        assert_eq!(events.last().unwrap()["event"],"failed");
        assert!(events.last().unwrap()["error"].as_str().unwrap().contains("effort"));
    }
    assert!(!dir.path().join("invocations.jsonl").exists());
    for (model,effort) in [("claude-opus-4-6","high"),("claude-opus-5-5","max")] {
        stology_core::dispatch(dir.path(), &json!({"op":"chat.preferences","provider":"claude","model":model,"effort":effort})).unwrap();
    }
    let prefs = stology_core::dispatch(dir.path(), &json!({"op":"chat.preferences"})).unwrap();
    assert_eq!(prefs["efforts"]["claude.claude-opus-4-6"],"high");
    assert_eq!(prefs["efforts"]["claude.claude-opus-5-5"],"max");
}

#[test]
fn web_access_is_always_on_for_new_and_resumed_chats_even_with_an_old_opt_out() {
    let (dir, ws) = claude_fixture();
    let root = dir.path();
    let call = |v| stology_core::dispatch(root, &v).unwrap();
    call(json!({"op":"chat.get","provider":"codex","workspace_id":ws}));
    let db = rusqlite::Connection::open(root.join("chat.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO preferences VALUES(?1, 'off')",
        [format!("chat.web.{ws}")],
    ).unwrap();
    drop(db);

    for subject in [&ws, &ws, &uuid::Uuid::new_v4().to_string()] {
        let question = json!({"workspace_id":subject,"provider":"codex",
            "text":"https://example.org/notes 에서 강의 자료 찾아줘"});
        let events = stream(root, question);
        assert_eq!(events.last().unwrap()["answer"], "live", "{events:?}");
        assert_eq!(searches(&events), [true, false]);
        let state = call(json!({"op":"chat.get","provider":"codex","workspace_id":subject}));
        assert!(state.get("web_enabled").is_none());
        assert_eq!(state["session_id"], "fixture-session");
        let mut sources = events[0].clone();
        sources["op"] = json!("chat.sources");
        assert!(call(sources).is_null());
        let events = run_claude(root, subject, "claude-opus-4-6", "high");
        assert_eq!(events.last().unwrap()["event"], "completed", "{events:?}");
    }
}

/// The search states announced before the first word of the answer.
fn searches(events: &[Value]) -> Vec<bool> {
    events.iter().take_while(|e| e["event"] != "text_delta")
        .filter(|e| e["event"] == "web_search")
        .map(|e| e["active"].as_bool().unwrap()).collect()
}
#[test]
fn claude_announces_a_web_search_once_and_its_end() {
    let (dir, ws) = claude_fixture();
    assert!(searches(&run_claude(dir.path(), &ws, "claude-opus-4-6", "high")).is_empty());
    fs::write(dir.path().join("search-first"), "").unwrap();
    let events = run_claude(dir.path(), &ws, "claude-opus-4-6", "high");
    assert_eq!(searches(&events), [true, false], "{events:?}");
    assert_eq!(events.last().unwrap()["answer"], "fixture answer");
}

#[test]
fn claude_rejects_unexpected_tools_before_displaying_an_answer() {
    let (dir, ws) = claude_fixture();
    fs::write(dir.path().join("extra-tool"), "").unwrap();
    let events = run_claude(dir.path(), &ws, "claude-opus-4-6", "high");
    let last = events.last().unwrap();
    assert_eq!(last["event"], "failed", "{events:?}");
    assert!(last["error"].as_str().unwrap().contains("도구 제한"));
    assert_eq!(last["answer"], "");
}

#[test]
fn codex_reports_when_live_web_access_is_blocked() {
    let (dir, ws) = fixture();
    let root = dir.path();
    fs::write(root.join("blocked-web"), "").unwrap();
    let events = stream(root, json!({"workspace_id":ws,"provider":"codex","text":"질문"}));
    let last = events.last().unwrap();
    assert_eq!(last["event"], "failed", "{events:?}");
    assert!(last["error"].as_str().unwrap().contains("웹 검색 설정"));
}

#[test]
fn warm_chat_releases_execution_and_turn_locks_before_emitting_completed() {
    let (dir, ws) = fixture();
    let root = dir.path();
    let mut p = Command::new(env!("CARGO_BIN_EXE_stology-core"))
        .args(["--root", root.to_str().unwrap(), "--chat-stream"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = p.stdin.take().unwrap();
    let mut reader = BufReader::new(p.stdout.take().unwrap());
    for turn_idx in 0..10 {
        writeln!(
            input,
            "{}",
            json!({
                "workspace_id": ws,
                "provider": "codex",
                "model": "gpt-6.1-terra",
                "effort": "medium",
                "text": format!("https://example.org/notes turn {turn_idx}")
            })
        )
        .unwrap();
        input.flush().unwrap();
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap();
            assert!(n > 0, "unexpected EOF on turn {turn_idx}");
            let ev: Value = serde_json::from_str(&line).unwrap();
            if ev["event"] == "completed" {
                stology_core::chat::ExecutionLock::acquire(root).unwrap_or_else(|e| {
                    panic!("ai-execution.lock still held on completed (turn {turn_idx}): {e:#}")
                });
                stology_core::dispatch(
                    root,
                    &json!({"op":"chat.new","workspace_id":ws,"provider":"codex"}),
                )
                .unwrap_or_else(|e| {
                    panic!("chat-turn.lock still held on completed (turn {turn_idx}): {e:#}")
                });
                break;
            }
            assert_ne!(ev["event"], "failed", "{ev}");
        }
    }
    writeln!(input, r#"{{"op":"close"}}"#).unwrap();
    input.flush().unwrap();
    drop(input);
    assert!(p.wait().unwrap().success());
}
