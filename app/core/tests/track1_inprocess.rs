//! Empirical Gate 2 regression tests for Track 1:
//! 1. Cross-process WAL visibility with pooled in-process connections (`dispatch_inprocess`).
//! 2. `graph.get` `stale` flag (including same-size mtime/byte changes) & `remove_source` cleanup for `deleted=1` docs.
//! 3. `chat.draft` fallthrough regression (no followup/storage queries, returns `{"saved": true}`).
//! 4. Stat pre-check same-size / touched-mtime edge case on `note.read`.
//! 5. `providers::core_binary()` resolution for sibling `stology-core` and `STOLOGY_CORE` override.
mod common;
use common::{call, request};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use stology_core::dispatch_inprocess;

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn create_note(root: &Path, ws: &str, title: &str, body: &str) -> Value {
    let d = dispatch_inprocess(
        root,
        &json!({"op":"draft.create","workspace_id":ws,"body":body}),
    )
    .unwrap();
    dispatch_inprocess(
        root,
        &json!({"op":"note.save","draft_id":d["id"],"title":title}),
    )
    .unwrap()
}

fn bump_mtime_ns(path: &Path, add_nsec: i64) {
    let m = fs::metadata(path).unwrap();
    let mut sec = m.mtime();
    let mut nsec = m.mtime_nsec() + add_nsec;
    if nsec >= 1_000_000_000 {
        sec += nsec / 1_000_000_000;
        nsec %= 1_000_000_000;
    }
    let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    let times = [
        libc::timespec {
            tv_sec: m.atime(),
            tv_nsec: m.atime_nsec(),
        },
        libc::timespec {
            tv_sec: sec,
            tv_nsec: nsec,
        },
    ];
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0) };
    assert_eq!(rc, 0, "utimensat failed: {}", std::io::Error::last_os_error());
}

#[test]
fn cross_process_wal_visibility_with_warm_inprocess_pools() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // 1. Warm up in-process pooled connections across Storage, Knowledge, and Chat.
    let ws = dispatch_inprocess(root, &json!({"op":"workspace.create","name":"WAL검증"}))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let n1 = create_note(root, &ws, "노트1", "물은 액체의 한 종류이다.");
    let snap = dispatch_inprocess(root, &json!({"op":"source.snapshot","id":n1["id"]})).unwrap();
    let ext = stology_core::knowledge::extract(
        root,
        Path::new(snap["immutable_path"].as_str().unwrap()),
    )
    .unwrap();

    // Repeated reads + an intentional error path to exercise connection pool reuse & rollback.
    for _ in 0..5 {
        let g = dispatch_inprocess(root, &json!({"op":"graph.get","workspace_id":ws})).unwrap();
        assert_eq!(g["concepts"], json!([]));
        let t = dispatch_inprocess(root, &json!({"op":"tree","workspace_id":ws})).unwrap();
        assert_eq!(t["entries"].as_array().unwrap().len(), 1);
        let c = dispatch_inprocess(
            root,
            &json!({"op":"chat.get","workspace_id":ws,"provider":"codex"}),
        )
        .unwrap();
        assert_eq!(c["draft"], "");
        let _ = dispatch_inprocess(root, &json!({"op":"distill.status","workspace_id":ws})).unwrap();
        let _ = dispatch_inprocess(root, &json!({"op":"ontology.status","workspace_id":ws})).unwrap();
    }
    assert!(dispatch_inprocess(root, &json!({"op":"note.read","id":"nonexistent-id"})).is_err());

    // 2. Modify knowledge.sqlite, chat.sqlite3, and storage.sqlite from separate stology-core child processes.
    // Child A: graph.apply (simulating --worker writing knowledge.sqlite)
    call(
        root,
        json!({
            "op":"graph.apply",
            "workspace_id":ws,
            "material_id":n1["id"],
            "input_hash":ext.input_hash,
            "provider":"fixture",
            "model":"test-model",
            "result":{
                "concepts":[
                    {"id":"c1","name":"양자","aliases":[],"definition":"불연속 에너지 단위"},
                    {"id":"c2","name":"중첩","aliases":[],"definition":"상태들의 선형 결합"}
                ],
                "relations":[
                    {"id":"r1","label":"특징","aliases":[],"definition":"성질을 가진다","directed":true}
                ],
                "assertions":[
                    {
                        "subject":"c1",
                        "relation":"r1",
                        "object":"c2",
                        "condition":"",
                        "negated":false,
                        "evidence":[{
                            "locator":{"kind":"paragraph","index":1},
                            "quote":"물은 액체의 한 종류이다.",
                            "image_path":null,
                            "region":null
                        }]
                    }
                ]
            }
        }),
    );

    // Child B: chat.draft + direct turn insert + chat.save (simulating --chat-stream writing chat.sqlite3)
    let draft_res = call(
        root,
        json!({"op":"chat.draft","workspace_id":ws,"provider":"codex","draft":"자식 프로세스 초안"}),
    );
    assert_eq!(draft_res, json!({"saved": true}));

    let chat_state = call(root, json!({"op":"chat.get","workspace_id":ws,"provider":"codex"}));
    let conv_id = chat_state["id"].as_str().unwrap().to_owned();
    {
        let chat_db = Connection::open(root.join("chat.sqlite3")).unwrap();
        chat_db
            .execute(
                "INSERT INTO turns(id,conversation,run,user,answer,state,error,created) VALUES('t1',?1,'run1','질문','','running','','2026-12-15T00:00:00Z')",
                [&conv_id],
            )
            .unwrap();
    }
    call(
        root,
        json!({
            "op":"chat.save",
            "workspace_id":ws,
            "provider":"codex",
            "turn_id":"t1",
            "run_id":"run1",
            "answer":"자식 프로세스 답변",
            "state":"completed"
        }),
    );

    // Child C: note.create (writing storage.sqlite)
    let n2 = call(root, json!({"op":"note.create","workspace_id":ws}));

    // 3. The VERY NEXT dispatch_inprocess call must immediately see every child commit (no pinned WAL snapshot).
    let g_after = dispatch_inprocess(root, &json!({"op":"graph.get","workspace_id":ws})).unwrap();
    let names: Vec<&str> = g_after["concepts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert!(names.contains(&"양자") && names.contains(&"중첩"), "{g_after}");

    let chat_after =
        dispatch_inprocess(root, &json!({"op":"chat.get","workspace_id":ws,"provider":"codex"}))
            .unwrap();
    assert_eq!(chat_after["draft"], "자식 프로세스 초안");
    assert_eq!(chat_after["turns"].as_array().unwrap().len(), 1);
    assert_eq!(chat_after["turns"][0]["answer"], "자식 프로세스 답변");

    let tree_after = dispatch_inprocess(root, &json!({"op":"tree","workspace_id":ws})).unwrap();
    let entries = tree_after["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().any(|e| e["id"] == n2["id"]));
    let n1_entry = entries.iter().find(|e| e["id"] == n1["id"]).unwrap();
    assert_eq!(n1_entry["analysis_state"], "analysed");
}

#[test]
fn graph_get_detects_same_size_mtime_stale_and_cleans_deleted_docs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let ws = dispatch_inprocess(root, &json!({"op":"workspace.create","name":"그래프검증"}))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let body1 = "물은 액체의 한 종류이다.";
    let body1_same_len = "불은 액체의 한 종류이다.";
    assert_eq!(body1.len(), body1_same_len.len());

    let n1 = create_note(root, &ws, "자료1", body1);
    let n2 = create_note(root, &ws, "자료2", "얼음은 고체의 한 종류이다.");

    let snap1 = dispatch_inprocess(root, &json!({"op":"source.snapshot","id":n1["id"]})).unwrap();
    let ext1 = stology_core::knowledge::extract(
        root,
        Path::new(snap1["immutable_path"].as_str().unwrap()),
    )
    .unwrap();
    dispatch_inprocess(
        root,
        &json!({
            "op":"graph.apply",
            "workspace_id":ws,
            "material_id":n1["id"],
            "input_hash":ext1.input_hash,
            "provider":"fixture",
            "model":"m",
            "result":{
                "concepts":[
                    {"id":"a","name":"물","aliases":[],"definition":"액체"},
                    {"id":"b","name":"액체","aliases":[],"definition":"유체"}
                ],
                "relations":[{"id":"r","label":"종류","aliases":[],"definition":"종류","directed":true}],
                "assertions":[{
                    "subject":"a","relation":"r","object":"b","condition":"","negated":false,
                    "evidence":[{"locator":{"kind":"paragraph","index":1},"quote":body1,"image_path":null,"region":null}]
                }]
            }
        }),
    )
    .unwrap();

    let snap2 = dispatch_inprocess(root, &json!({"op":"source.snapshot","id":n2["id"]})).unwrap();
    let ext2 = stology_core::knowledge::extract(
        root,
        Path::new(snap2["immutable_path"].as_str().unwrap()),
    )
    .unwrap();
    dispatch_inprocess(
        root,
        &json!({
            "op":"graph.apply",
            "workspace_id":ws,
            "material_id":n2["id"],
            "input_hash":ext2.input_hash,
            "provider":"fixture",
            "model":"m",
            "result":{
                "concepts":[
                    {"id":"c","name":"얼음","aliases":[],"definition":"고체"},
                    {"id":"d","name":"고체","aliases":[],"definition":"상태"}
                ],
                "relations":[{"id":"r","label":"종류","aliases":[],"definition":"종류","directed":true}],
                "assertions":[{
                    "subject":"c","relation":"r","object":"d","condition":"","negated":false,
                    "evidence":[{"locator":{"kind":"paragraph","index":1},"quote":"얼음은 고체의 한 종류이다.","image_path":null,"region":null}]
                }]
            }
        }),
    )
    .unwrap();

    // Baseline: both sources fresh (stale == false).
    let g0 = dispatch_inprocess(root, &json!({"op":"graph.get","workspace_id":ws})).unwrap();
    assert!(g0["sources"].as_array().unwrap().iter().all(|s| s["stale"] == false), "{g0}");

    // Overwrite n1 on disk with identical byte length and bumped mtime.
    let n1_path = Path::new(n1["absolute_path"].as_str().unwrap());
    fs::write(n1_path, body1_same_len.as_bytes()).unwrap();
    bump_mtime_ns(n1_path, 5_000_000);

    let g1 = dispatch_inprocess(root, &json!({"op":"graph.get","workspace_id":ws})).unwrap();
    let s1 = g1["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["material_id"] == n1["id"])
        .unwrap();
    let s2 = g1["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["material_id"] == n2["id"])
        .unwrap();
    assert_eq!(s1["stale"], true, "n1 should be marked stale: {g1}");
    assert_eq!(s2["stale"], false, "n2 should remain fresh: {g1}");
    let ev1 = g1["assertions"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|a| a["evidence"].as_array().unwrap())
        .find(|e| e["material_id"] == n1["id"])
        .unwrap();
    assert_eq!(ev1["stale"], true, "n1 evidence should be marked stale: {g1}");

    // Restore original bytes with new mtime -> stale should clear back to false.
    fs::write(n1_path, body1.as_bytes()).unwrap();
    bump_mtime_ns(n1_path, 5_000_000);
    let g2 = dispatch_inprocess(root, &json!({"op":"graph.get","workspace_id":ws})).unwrap();
    assert!(g2["sources"].as_array().unwrap().iter().all(|s| s["stale"] == false), "{g2}");

    // Simulate storage tombstoning n1 (`deleted=1`) before graph cleanup.
    {
        let kdb = Connection::open(root.join("knowledge.sqlite")).unwrap();
        kdb.execute(
            "INSERT OR REPLACE INTO ont_material_state(workspace,material_id,input_hash,quality,provider,model,run_id) VALUES(?1,?2,?3,'ok','fixture','m','run1')",
            params![ws, n1["id"].as_str().unwrap(), ext1.input_hash],
        )
        .unwrap();
        let sdb = Connection::open(root.join("storage.sqlite")).unwrap();
        sdb.execute(
            "UPDATE documents SET deleted=1 WHERE id=?1",
            [n1["id"].as_str().unwrap()],
        )
        .unwrap();
    }

    let g3 = dispatch_inprocess(root, &json!({"op":"graph.get","workspace_id":ws})).unwrap();
    let source_ids: Vec<&str> = g3["sources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["material_id"].as_str())
        .collect();
    assert_eq!(source_ids, vec![n2["id"].as_str().unwrap()], "{g3}");
    let concept_names: Vec<&str> = g3["concepts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert!(!concept_names.contains(&"물") && concept_names.contains(&"얼음"), "{g3}");

    // Verify knowledge.sqlite tables were actually cleaned for n1.
    let kdb = Connection::open(root.join("knowledge.sqlite")).unwrap();
    let n1_id = n1["id"].as_str().unwrap();
    for sql in [
        "SELECT count(*) FROM sources WHERE material_id=?1",
        "SELECT count(*) FROM supports WHERE material_id=?1",
        "SELECT count(*) FROM ont_material_state WHERE material_id=?1",
    ] {
        let count: i64 = kdb.query_row(sql, [n1_id], |r| r.get(0)).unwrap();
        assert_eq!(count, 0, "leftover rows for {n1_id} in {sql}");
    }
}

#[test]
fn chat_draft_does_not_fall_through_to_followups_or_storage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let ws = dispatch_inprocess(root, &json!({"op":"workspace.create","name":"초안회귀"}))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let deleted_doc = create_note(root, &ws, "삭제될자료", "본문");
    let deleted_id = deleted_doc["id"].as_str().unwrap().to_owned();
    let missing_id = uuid::Uuid::new_v4().to_string();

    {
        let sdb = Connection::open(root.join("storage.sqlite")).unwrap();
        sdb.execute("UPDATE documents SET deleted=1 WHERE id=?1", [&deleted_id])
            .unwrap();
    }

    let conv = dispatch_inprocess(
        root,
        &json!({"op":"chat.get","workspace_id":ws,"provider":"codex"}),
    )
    .unwrap();
    let conv_id = conv["id"].as_str().unwrap().to_owned();

    // Attach a turn + followup referencing both the deleted doc and a missing doc.
    {
        let cdb = Connection::open(root.join("chat.sqlite3")).unwrap();
        cdb.execute(
            "INSERT INTO turns(id,conversation,run,user,answer,state,error,created) VALUES('turn1',?1,'r1','질문','답변','completed','','2026-12-15T00:00:00Z')",
            [&conv_id],
        )
        .unwrap();
        let followup = json!({
            "sources": [
                {"doc": {"id": deleted_id, "title": "삭제됨"}},
                {"doc": {"id": missing_id, "title": "없음"}}
            ]
        });
        cdb.execute(
            "INSERT INTO turn_followups(turn_id,payload) VALUES('turn1',?1)",
            [followup.to_string()],
        )
        .unwrap();
    }

    // 1. CLI --request chat.draft returns {"ok": true, "result": {"saved": true}}
    let cli_resp = request(
        root,
        json!({"op":"chat.draft","workspace_id":ws,"provider":"codex","draft":"첫번째 초안"}),
    );
    assert_eq!(cli_resp["ok"], true, "{cli_resp}");
    assert_eq!(cli_resp["result"], json!({"saved": true}));

    // 2. Remove storage.sqlite completely to prove chat.draft never queries followups/storage!
    for suffix in ["", "-wal", "-shm"] {
        let p = root.join(format!("storage.sqlite{suffix}"));
        if p.exists() {
            fs::remove_file(p).unwrap();
        }
    }
    let inproc_resp = dispatch_inprocess(
        root,
        &json!({"op":"chat.draft","workspace_id":ws,"provider":"codex","draft":"스토리지 없이 저장"}),
    )
    .unwrap();
    assert_eq!(inproc_resp, json!({"saved": true}));

    let cdb = Connection::open(root.join("chat.sqlite3")).unwrap();
    let saved_draft: String = cdb
        .query_row("SELECT draft FROM conversations WHERE id=?1", [&conv_id], |r| r.get(0))
        .unwrap();
    assert_eq!(saved_draft, "스토리지 없이 저장");
}

#[test]
fn stat_precheck_detects_same_size_and_touched_mtime_on_note_read() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let ws = dispatch_inprocess(root, &json!({"op":"workspace.create","name":"스탯검증"}))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let body1 = "alpha beta gamma";
    let body2 = "ALPHA BETA GAMMA";
    assert_eq!(body1.len(), body2.len());

    let n = create_note(root, &ws, "동일크기", body1);
    let id = n["id"].as_str().unwrap().to_owned();
    let path = Path::new(n["absolute_path"].as_str().unwrap()).to_path_buf();

    // Cached fast path read (draft.create=v1 -> note.save=v2)
    let r1 = dispatch_inprocess(root, &json!({"op":"note.read","id":id})).unwrap();
    let v0 = r1["version"].as_i64().unwrap();
    assert_eq!(v0, 2);
    assert_eq!(r1["hash"], sha256_hex(body1.as_bytes()));
    assert_eq!(r1["body"], body1);

    // Overwrite with identical byte size + changed mtime -> must recompute hash & bump version.
    fs::write(&path, body2.as_bytes()).unwrap();
    bump_mtime_ns(&path, 5_000_000);
    let r2 = dispatch_inprocess(root, &json!({"op":"note.read","id":id})).unwrap();
    assert_eq!(r2["version"], v0 + 1, "{r2}");
    assert_eq!(r2["hash"], sha256_hex(body2.as_bytes()), "{r2}");
    assert_eq!(r2["body"], body2, "{r2}");

    // Touch mtime without changing bytes -> must detect mtime mismatch, re-hash, keep version == v0 + 1, and refresh DB mtime.
    bump_mtime_ns(&path, 7_000_000);
    let touched_meta = fs::metadata(&path).unwrap();
    let r3 = dispatch_inprocess(root, &json!({"op":"note.read","id":id})).unwrap();
    assert_eq!(r3["version"], v0 + 1, "{r3}");
    assert_eq!(r3["hash"], sha256_hex(body2.as_bytes()), "{r3}");

    let sdb = Connection::open(root.join("storage.sqlite")).unwrap();
    let (db_sec, db_nsec): (i64, i64) = sdb
        .query_row(
            "SELECT file_mtime_sec, file_mtime_nsec FROM documents WHERE id=?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(db_sec, touched_meta.mtime());
    assert_eq!(db_nsec, touched_meta.mtime_nsec());

    // NULL legacy stat columns + same-size overwrite -> must recompute hash & bump version.
    let body3 = "12345 6789 0abcd";
    assert_eq!(body3.len(), body2.len());
    sdb.execute(
        "UPDATE documents SET file_size=NULL, file_mtime_sec=NULL, file_mtime_nsec=NULL WHERE id=?1",
        [&id],
    )
    .unwrap();
    drop(sdb);
    fs::write(&path, body3.as_bytes()).unwrap();
    let r4 = dispatch_inprocess(root, &json!({"op":"note.read","id":id})).unwrap();
    assert_eq!(r4["version"], v0 + 2, "{r4}");
    assert_eq!(r4["hash"], sha256_hex(body3.as_bytes()), "{r4}");
}

#[test]
fn providers_core_binary_resolves_sibling_and_env_override() {
    // Subprocess entry point when spawned as a non-`stology-core` executable (`stology-local`).
    if let Ok(root_str) = std::env::var("TRACK1_CORE_BINARY_PROBE_ROOT") {
        let ws = std::env::var("TRACK1_CORE_BINARY_PROBE_WS").unwrap();
        let res = dispatch_inprocess(
            Path::new(&root_str),
            &json!({"op":"organize.start","workspace_id":ws}),
        )
        .unwrap();
        assert_eq!(res["state"], "queued", "{res}");
        return;
    }

    let spy_script = r#"#!/usr/bin/env python3
import json, os, sys, time
root = sys.argv[sys.argv.index('--root') + 1]
out = os.path.join(root, 'worker-spawn.json')
tmp = out + '.tmp'
with open(tmp, 'w') as f:
    json.dump({'argv0': sys.argv[0], 'args': sys.argv[1:]}, f)
os.replace(tmp, out)
time.sleep(0.3)
"#;

    let wait_spawned = |path: &Path| -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(text) = fs::read_to_string(path) {
                if let Ok(v) = serde_json::from_str(&text) {
                    return v;
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for {}", path.display());
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    let fake_codex = r##"#!/usr/bin/env python3
import sys, json
a = sys.argv
if 'login' in a:
    print('Logged in using ChatGPT'); sys.exit(0)
if 'app-server' in a:
    for line in sys.stdin:
        v = json.loads(line); m = v.get('method'); i = v.get('id')
        if m == 'initialize': r = {}
        elif m == 'model/list':
            e = [{'reasoningEffort': x} for x in ['low', 'medium', 'high']]
            r = {'data': [{'model': 'gpt-6.1-sol', 'displayName': 'gpt-6.1-sol', 'isDefault': True, 'defaultReasoningEffort': 'medium', 'supportedReasoningEfforts': e}]}
        elif m == 'config/read':
            r = {'config': {'mcp_servers': {}, 'default_permissions': 'stology_chat', 'permissions': {'stology_chat': {'network': {'enabled': False}}}, 'features': {'skip_host_skill_discovery': True, 'hooks': False, 'plugins': False}}}
        else: continue
        print(json.dumps({'id': i, 'result': r}), flush=True)
    sys.exit(0)
"##;

    // Case A: STOLOGY_CORE unset -> resolves sibling `stology-core` next to `stology-local`.
    {
        let (dir, ws) = common::fixture(fake_codex);
        let root = dir.path();
        create_note(root, &ws, "자료", "물은 액체의 한 종류이다.");

        let bin_dir = root.join("app-bundle");
        fs::create_dir_all(&bin_dir).unwrap();
        let fake_ui_exe = bin_dir.join("stology-local");
        fs::copy(std::env::current_exe().unwrap(), &fake_ui_exe).unwrap();
        let sibling_core = bin_dir.join("stology-core");
        fs::write(&sibling_core, spy_script).unwrap();
        fs::set_permissions(&sibling_core, fs::Permissions::from_mode(0o755)).unwrap();

        let out = Command::new(&fake_ui_exe)
            .args(["--exact", "providers_core_binary_resolves_sibling_and_env_override", "--nocapture"])
            .env_remove("STOLOGY_CORE")
            .env("TRACK1_CORE_BINARY_PROBE_ROOT", root)
            .env("TRACK1_CORE_BINARY_PROBE_WS", &ws)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "probe failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );

        let spawned = wait_spawned(&root.join("worker-spawn.json"));
        assert_eq!(
            fs::canonicalize(spawned["argv0"].as_str().unwrap()).unwrap(),
            fs::canonicalize(&sibling_core).unwrap(),
            "{spawned}"
        );
        assert_eq!(spawned["args"][0], "--root");
        assert_eq!(spawned["args"][2], "--worker");
    }

    // Case B: Empty STOLOGY_CORE="" -> still falls back to sibling `stology-core`.
    {
        let (dir, ws) = common::fixture(fake_codex);
        let root = dir.path();
        create_note(root, &ws, "자료", "물은 액체의 한 종류이다.");

        let bin_dir = root.join("app-bundle");
        fs::create_dir_all(&bin_dir).unwrap();
        let fake_ui_exe = bin_dir.join("stology-local");
        fs::copy(std::env::current_exe().unwrap(), &fake_ui_exe).unwrap();
        let sibling_core = bin_dir.join("stology-core");
        fs::write(&sibling_core, spy_script).unwrap();
        fs::set_permissions(&sibling_core, fs::Permissions::from_mode(0o755)).unwrap();

        let out = Command::new(&fake_ui_exe)
            .args(["--exact", "providers_core_binary_resolves_sibling_and_env_override", "--nocapture"])
            .env("STOLOGY_CORE", "")
            .env("TRACK1_CORE_BINARY_PROBE_ROOT", root)
            .env("TRACK1_CORE_BINARY_PROBE_WS", &ws)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let spawned = wait_spawned(&root.join("worker-spawn.json"));
        assert_eq!(
            fs::canonicalize(spawned["argv0"].as_str().unwrap()).unwrap(),
            fs::canonicalize(&sibling_core).unwrap(),
            "{spawned}"
        );
    }

    // Case C: Non-empty STOLOGY_CORE override wins over sibling `stology-core`.
    {
        let (dir, ws) = common::fixture(fake_codex);
        let root = dir.path();
        create_note(root, &ws, "자료", "물은 액체의 한 종류이다.");

        let bin_dir = root.join("app-bundle");
        fs::create_dir_all(&bin_dir).unwrap();
        let fake_ui_exe = bin_dir.join("stology-local");
        fs::copy(std::env::current_exe().unwrap(), &fake_ui_exe).unwrap();
        let sibling_core = bin_dir.join("stology-core");
        fs::write(&sibling_core, "#!/bin/sh\nexit 99\n").unwrap();
        fs::set_permissions(&sibling_core, fs::Permissions::from_mode(0o755)).unwrap();

        let override_core = root.join("custom-core-bin");
        fs::write(&override_core, spy_script).unwrap();
        fs::set_permissions(&override_core, fs::Permissions::from_mode(0o755)).unwrap();

        let out = Command::new(&fake_ui_exe)
            .args(["--exact", "providers_core_binary_resolves_sibling_and_env_override", "--nocapture"])
            .env("STOLOGY_CORE", &override_core)
            .env("TRACK1_CORE_BINARY_PROBE_ROOT", root)
            .env("TRACK1_CORE_BINARY_PROBE_WS", &ws)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let spawned = wait_spawned(&root.join("worker-spawn.json"));
        assert_eq!(
            fs::canonicalize(spawned["argv0"].as_str().unwrap()).unwrap(),
            fs::canonicalize(&override_core).unwrap(),
            "{spawned}"
        );
    }
}

#[test]
fn concurrent_inprocess_pools_and_subject_layer_graph_get() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let ws = dispatch_inprocess(root, &json!({"op":"workspace.create","name":"동시성검증"}))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let n1 = create_note(root, &ws, "자료1", "물은 액체의 한 종류이다.");
    let n2 = create_note(root, &ws, "자료2", "얼음은 고체의 한 종류이다.");
    let _ = dispatch_inprocess(root, &json!({"op":"chat.get","workspace_id":ws,"provider":"codex"})).unwrap();

    let snap1 = dispatch_inprocess(root, &json!({"op":"source.snapshot","id":n1["id"]})).unwrap();
    let ext1 = stology_core::knowledge::extract(root, Path::new(snap1["immutable_path"].as_str().unwrap())).unwrap();
    dispatch_inprocess(
        root,
        &json!({
            "op":"graph.apply","workspace_id":ws,"material_id":n1["id"],"input_hash":ext1.input_hash,
            "provider":"fixture","model":"m",
            "result":{
                "concepts":[{"id":"a","name":"물","aliases":[],"definition":"액체"},{"id":"b","name":"액체","aliases":[],"definition":"유체"}],
                "relations":[{"id":"r","label":"종류","aliases":[],"definition":"종류","directed":true}],
                "assertions":[{"subject":"a","relation":"r","object":"b","condition":"","negated":false,"evidence":[{"locator":{"kind":"paragraph","index":1},"quote":"물은 액체의 한 종류이다.","image_path":null,"region":null}]}]
            }
        }),
    )
    .unwrap();

    let snap2 = dispatch_inprocess(root, &json!({"op":"source.snapshot","id":n2["id"]})).unwrap();
    let ext2 = stology_core::knowledge::extract(root, Path::new(snap2["immutable_path"].as_str().unwrap())).unwrap();
    dispatch_inprocess(
        root,
        &json!({
            "op":"graph.apply","workspace_id":ws,"material_id":n2["id"],"input_hash":ext2.input_hash,
            "provider":"fixture","model":"m",
            "result":{
                "concepts":[{"id":"c","name":"얼음","aliases":[],"definition":"고체"},{"id":"d","name":"고체","aliases":[],"definition":"상태"}],
                "relations":[{"id":"r","label":"종류","aliases":[],"definition":"종류","directed":true}],
                "assertions":[{"subject":"c","relation":"r","object":"d","condition":"","negated":false,"evidence":[{"locator":{"kind":"paragraph","index":1},"quote":"얼음은 고체의 한 종류이다.","image_path":null,"region":null}]}]
            }
        }),
    )
    .unwrap();

    // Promote to subject layer by inserting an ont_revisions row.
    {
        let kdb = Connection::open(root.join("knowledge.sqlite")).unwrap();
        kdb.execute(
            "INSERT INTO ont_revisions(workspace,revision,created_at,run_id,summary) VALUES(?1,1,'2026-12-15T00:00:00Z','run1','{}')",
            [&ws],
        )
        .unwrap();
    }

    // Concurrent multi-thread readers & writers on the same root.
    let mut handles = Vec::new();
    for tid in 0..6 {
        let root_buf = root.to_path_buf();
        let ws_id = ws.clone();
        let n1_id = n1["id"].as_str().unwrap().to_owned();
        handles.push(std::thread::spawn(move || {
            for iter in 0..10 {
                let g = dispatch_inprocess(&root_buf, &json!({"op":"graph.get","workspace_id":ws_id})).unwrap();
                assert_eq!(g["layer"], "subject");
                let _ = dispatch_inprocess(&root_buf, &json!({"op":"tree","workspace_id":ws_id})).unwrap();
                let _ = dispatch_inprocess(&root_buf, &json!({"op":"note.read","id":n1_id})).unwrap();
                let _ = dispatch_inprocess(
                    &root_buf,
                    &json!({"op":"chat.draft","workspace_id":ws_id,"provider":"codex","draft":format!("t{tid}-{iter}")}),
                )
                .unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    // Same-size mtime change on n1 in subject layer -> stale: true
    let n1_path = Path::new(n1["absolute_path"].as_str().unwrap());
    fs::write(n1_path, "불은 액체의 한 종류이다.".as_bytes()).unwrap();
    bump_mtime_ns(n1_path, 5_000_000);
    let g_subj = dispatch_inprocess(root, &json!({"op":"graph.get","workspace_id":ws})).unwrap();
    assert_eq!(g_subj["layer"], "subject");
    let s1 = g_subj["sources"].as_array().unwrap().iter().find(|s| s["material_id"] == n1["id"]).unwrap();
    assert_eq!(s1["stale"], true, "{g_subj}");

    // Deleted n1 in storage.sqlite -> subject layer graph.get removes it cleanly.
    {
        let sdb = Connection::open(root.join("storage.sqlite")).unwrap();
        sdb.execute("UPDATE documents SET deleted=1 WHERE id=?1", [n1["id"].as_str().unwrap()]).unwrap();
    }
    let g_after_del = dispatch_inprocess(root, &json!({"op":"graph.get","workspace_id":ws})).unwrap();
    assert_eq!(g_after_del["layer"], "subject");
    assert_eq!(g_after_del["sources"].as_array().unwrap().len(), 1);
    assert_eq!(g_after_del["sources"][0]["material_id"], n2["id"]);
}
