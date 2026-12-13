//! Inline browser translation against a fake Codex CLI: uses the `translate`
//! helper stage's configured model and returns structured Korean output.
mod common;
use common::{call, calls, request};
use serde_json::json;

const PROVIDER: &str = r##"#!/usr/bin/env python3
import sys, json, os
root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
a = sys.argv
if 'login' in a:
    print('Logged in using ChatGPT')
    sys.exit(0)
if 'app-server' in a:
    for line in sys.stdin:
        v = json.loads(line)
        m = v.get('method')
        i = v.get('id')
        if m == 'initialize':
            r = {}
        elif m == 'model/list':
            e = [{'reasoningEffort': x} for x in ['low', 'medium', 'high']]
            r = {'data': [
                {'model': n, 'displayName': n, 'isDefault': n == 'gpt-6.1-sol',
                 'defaultReasoningEffort': 'medium', 'supportedReasoningEfforts': e}
                for n in ['gpt-6.1-sol', 'gpt-6.1-terra', 'gpt-6-luna']
            ]}
        elif m == 'config/read':
            r = {'config': {'mcp_servers': {}, 'default_permissions': 'stology_chat',
                 'permissions': {'stology_chat': {'network': {'enabled': False}}},
                 'features': {'skip_host_skill_discovery': True, 'hooks': False, 'plugins': False}}}
        else:
            continue
        print(json.dumps({'id': i, 'result': r}), flush=True)
    sys.exit(0)

prompt = sys.stdin.read()
out = a[a.index('--output-last-message') + 1]
model = a[a.index('--model') + 1] if '--model' in a else ''
inp = json.loads(prompt.rsplit('## INPUT\n\n```json\n', 1)[1].rsplit('\n```', 1)[0])
with open(os.path.join(root, 'fake-calls.jsonl'), 'a') as f:
    f.write(json.dumps({'model': model, 'input': inp}, ensure_ascii=False) + '\n')

result = {
    'translations': [
        {
            'id': seg['id'],
            'translation': (
                f"[{model}] 미토콘드리아는 세포 호흡으로 ATP를 생성합니다."
                if seg['id'] == 1
                else "또한 세포 대사를 조절합니다."
            )
        }
        for seg in inp['segments']
    ]
}
open(out, 'w').write(json.dumps(result, ensure_ascii=False))
print(json.dumps({'type': 'turn.completed', 'model': model, 'usage': {'input_tokens': 40, 'output_tokens': 24}}))
"##;

#[test]
fn browser_translate_uses_default_fast_tier_and_respects_custom_model_setting() {
    let (dir, _) = common::fixture(PROVIDER);
    let root = dir.path();

    // 1. Default auto mode routes `translate` to the fast tier (`gpt-6-luna`).
    let tiers = call(root, json!({"op": "ai.tiers", "provider": "codex", "mode": "auto"}));
    assert_eq!(tiers["stages"]["translate"]["tier"], "fast");
    assert_eq!(tiers["stages"]["translate"]["model"], "gpt-6-luna");

    let first = call(root, json!({
        "op": "translate.text",
        "text": "Mitochondria generate ATP through cellular respiration. They also regulate cellular metabolism.",
        "page_title": "Cellular respiration",
        "page_url": "https://example.org/bio",
    }));
    assert_eq!(first["provider"], "codex");
    assert_eq!(first["model"], "gpt-6-luna");
    assert_eq!(first["lines"].as_array().unwrap().len(), 2);
    assert_eq!(first["lines"][0]["source"], "Mitochondria generate ATP through cellular respiration.");
    assert_eq!(first["lines"][0]["translation"], "[gpt-6-luna] 미토콘드리아는 세포 호흡으로 ATP를 생성합니다.");
    assert_eq!(first["lines"][1]["translation"], "또한 세포 대사를 조절합니다.");
    assert_eq!(
        first["translation"],
        "[gpt-6-luna] 미토콘드리아는 세포 호흡으로 ATP를 생성합니다.\n또한 세포 대사를 조절합니다."
    );

    // 2. Picking a dedicated model for the `translate` helper overrides the default.
    call(root, json!({
        "op": "ai.settings.set",
        "helper_model": {
            "provider": "codex",
            "stage": "translate",
            "model": "gpt-6.1-sol",
            "effort": ""
        }
    }));
    let second = call(root, json!({
        "op": "translate.text",
        "text": "Mitochondria generate ATP through cellular respiration. They also regulate cellular metabolism.",
        "page_title": "Cellular respiration",
    }));
    assert_eq!(second["provider"], "codex");
    assert_eq!(second["model"], "gpt-6.1-sol");
    assert_eq!(second["lines"][0]["translation"], "[gpt-6.1-sol] 미토콘드리아는 세포 호흡으로 ATP를 생성합니다.");

    let sent = calls(root);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["model"], "gpt-6-luna");
    assert_eq!(sent[1]["model"], "gpt-6.1-sol");
    assert_eq!(sent[0]["input"]["page_title"], "Cellular respiration");

    // 3. Clearing the custom override returns to the mode's tier.
    call(root, json!({
        "op": "ai.settings.set",
        "helper_model": {
            "provider": "codex",
            "stage": "translate",
            "model": "",
            "effort": ""
        }
    }));
    let third = call(root, json!({
        "op": "translate.text",
        "text": "Mitochondria generate ATP through cellular respiration.",
    }));
    assert_eq!(third["model"], "gpt-6-luna");

    // 4. Empty input fails cleanly without invoking the CLI.
    let err = request(root, json!({"op": "translate.text", "text": "   "}));
    assert_eq!(err["ok"], false);
    assert_eq!(calls(root).len(), 3);
}
