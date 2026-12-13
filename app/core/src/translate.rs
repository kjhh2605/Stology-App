//! Inline English-to-Korean line-by-line translation for the in-app browser via
//! the connected subscription CLI configured for the `translate` helper stage.
use crate::{chat, providers, skills};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub const MAX_TEXT_BYTES: usize = 16 * 1024;
const MAX_TITLE_BYTES: usize = 256;
const MAX_URL_BYTES: usize = 512;
const LOCK_WAIT_SECS: u64 = 15;

const ABBREVIATIONS: [&str; 37] = [
    "e.g", "i.e", "eg", "ie", "al", "etc", "vs", "cf", "fig", "figs", "eq", "eqs",
    "sec", "secs", "tab", "no", "nos", "vol", "pp", "p", "dr", "mr", "mrs", "ms",
    "prof", "st", "jr", "sr", "inc", "ltd", "corp", "u.s", "u.k", "jan", "feb",
    "mar", "apr",
];

struct RemoveDir(PathBuf);
impl Drop for RemoveDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cut(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn is_closing_quote_or_bracket(ch: char) -> bool {
    matches!(ch, '"' | '\'' | '”' | '’' | ')' | ']' | '}')
}

fn is_sentence_starter(ch: char) -> bool {
    ch.is_uppercase()
        || ch.is_ascii_digit()
        || matches!(ch, '"' | '\'' | '“' | '‘' | '(' | '[')
        || !ch.is_ascii()
}

fn ends_with_abbreviation(prefix: &str) -> bool {
    let trimmed = prefix.trim_end();
    let token = trimmed
        .rsplit(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | '“' | '‘' | '/'))
        .next()
        .unwrap_or("");
    let cleaned = token
        .trim_end_matches('.')
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.')
        .to_ascii_lowercase();
    if cleaned.is_empty() {
        return false;
    }
    if cleaned.len() == 1 && cleaned.as_bytes()[0].is_ascii_alphabetic() {
        return true;
    }
    if ABBREVIATIONS.contains(&cleaned.as_str()) {
        return true;
    }
    matches!(
        cleaned.as_str(),
        "jun" | "jul" | "aug" | "sep" | "sept" | "oct" | "nov" | "dec"
    )
}

/// Deterministically splits selected English text into sequential sentences/lines
/// so every model produces exact 1-to-1 line-by-line bilingual pairs.
pub fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let chars: Vec<(usize, char)> = line.char_indices().collect();
        let mut start = 0usize;
        let mut i = 0usize;
        while i < chars.len() {
            let (byte_idx, ch) = chars[i];
            if matches!(ch, '.' | '!' | '?') {
                // Skip decimal numbers (e.g. 3.14, 10.1007) and ellipses (...).
                if ch == '.' {
                    let prev_digit = i > 0 && chars[i - 1].1.is_ascii_digit();
                    let next_digit = i + 1 < chars.len() && chars[i + 1].1.is_ascii_digit();
                    if prev_digit && next_digit {
                        i += 1;
                        continue;
                    }
                    if i + 1 < chars.len() && chars[i + 1].1 == '.' {
                        while i + 1 < chars.len() && chars[i + 1].1 == '.' {
                            i += 1;
                        }
                        i += 1;
                        continue;
                    }
                }
                let mut end_idx = i;
                while end_idx + 1 < chars.len()
                    && is_closing_quote_or_bracket(chars[end_idx + 1].1)
                {
                    end_idx += 1;
                }
                let end_byte = chars[end_idx].0 + chars[end_idx].1.len_utf8();
                let next_i = end_idx + 1;
                if next_i >= chars.len() {
                    let part = line[start..end_byte].trim();
                    if !part.is_empty() {
                        out.push(part.to_owned());
                    }
                    start = line.len();
                    break;
                }
                if chars[next_i].1.is_whitespace() {
                    let mut after_ws = next_i;
                    while after_ws < chars.len() && chars[after_ws].1.is_whitespace() {
                        after_ws += 1;
                    }
                    if after_ws < chars.len() {
                        let abbrev = ch == '.' && ends_with_abbreviation(&line[start..byte_idx]);
                        if !abbrev && is_sentence_starter(chars[after_ws].1) {
                            let part = line[start..end_byte].trim();
                            if !part.is_empty() {
                                out.push(part.to_owned());
                            }
                            start = chars[after_ws].0;
                            i = after_ws;
                            continue;
                        }
                    }
                }
            }
            i += 1;
        }
        if start < line.len() {
            let tail = line[start..].trim();
            if !tail.is_empty() {
                out.push(tail.to_owned());
            }
        }
    }
    out
}

fn align_lines(segments: &[String], raw: &Value) -> Result<Vec<Value>> {
    let items = raw.as_array().context("번역 결과 형식이 올바르지 않습니다")?;
    let mut by_id: HashMap<usize, String> = HashMap::new();
    let mut sequential: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let tr = item["translation"].as_str().map(str::trim).unwrap_or("");
        if tr.is_empty() {
            continue;
        }
        if let Some(id) = item["id"].as_u64() {
            by_id.entry(id as usize).or_insert_with(|| tr.to_owned());
        }
        sequential.push(tr.to_owned());
    }
    let mut aligned = Vec::with_capacity(segments.len());
    for (idx, source) in segments.iter().enumerate() {
        let id = idx + 1;
        let translation = by_id
            .get(&id)
            .cloned()
            .or_else(|| {
                (sequential.len() == segments.len())
                    .then(|| sequential.get(idx).cloned())
                    .flatten()
            });
        if let Some(translation) = translation {
            aligned.push(json!({"source": source, "translation": translation}));
        }
    }
    anyhow::ensure!(!aligned.is_empty(), "번역 결과가 비어 있습니다");
    Ok(aligned)
}

fn base_provider(root: &Path, settings: &Value, requested: Option<&str>) -> String {
    requested
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            settings["organize_provider"]
                .as_str()
                .filter(|p| ["codex", "claude"].contains(p))
                .map(str::to_owned)
        })
        .or_else(|| {
            fs::read(root.join("provider.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|v| v["provider"].as_str().map(str::to_owned))
                .filter(|p| ["codex", "claude"].contains(&p.as_str()))
        })
        .unwrap_or_else(|| "codex".into())
}

fn resolve(root: &Path, requested: Option<&str>) -> Result<(String, String, String, skills::Skill, u64)> {
    let settings = skills::settings(root);
    let base = base_provider(root, &settings, requested);
    anyhow::ensure!(
        ["codex", "claude"].contains(&base.as_str()),
        "지원하지 않는 공급자"
    );
    let provider = skills::helper_provider(&settings, "translate", &base).to_owned();
    let status = providers::status(root, &provider);
    anyhow::ensure!(
        status["installed"] == true,
        "공식 CLI가 설치되어 있지 않습니다. 구독 연결에서 설치해 주세요."
    );
    anyhow::ensure!(
        status["logged_in"] == true,
        "공식 CLI에 구독 계정으로 로그인해 주세요."
    );
    let catalog = chat::usable_models(root, &provider)?;
    let mode = settings["organize_mode"].as_str().unwrap_or("auto");
    let stage = skills::stage_plan_for(root, &provider, mode, &catalog, &["translate"])?["stages"]
        ["translate"]
        .clone();
    let chosen_provider = stage["provider"].as_str().unwrap_or(&provider).to_owned();
    let model = stage["model"]
        .as_str()
        .filter(|m| !m.is_empty())
        .context("번역에 쓸 모델을 찾지 못했습니다")?
        .to_owned();
    let effort = stage["effort"].as_str().unwrap_or("").to_owned();
    let skill = skills::load(root, "browser-translate", "")?;
    let timeout = skills::routing(root)?["timeouts_sec"]["translate"]
        .as_u64()
        .unwrap_or(120);
    Ok((chosen_provider, model, effort, skill, timeout))
}

fn translate_text(root: &Path, req: &Value) -> Result<Value> {
    let raw = req["text"].as_str().context("번역할 글이 필요합니다")?.trim();
    anyhow::ensure!(!raw.is_empty(), "번역할 글이 비어 있어요");
    anyhow::ensure!(
        raw.len() <= MAX_TEXT_BYTES,
        "한 번에 16KB 이내의 글만 번역할 수 있어요"
    );
    let segments = split_sentences(raw);
    anyhow::ensure!(!segments.is_empty(), "번역할 글이 비어 있어요");

    let job_id = match req["id"].as_str().filter(|s| !s.is_empty()) {
        Some(id) => {
            uuid::Uuid::parse_str(id).context("잘못된 번역 요청 ID")?;
            id.to_owned()
        }
        None => uuid::Uuid::new_v4().to_string(),
    };
    let job = root.join("jobs").join(&job_id);
    fs::create_dir_all(&job)?;
    let _cleanup = RemoveDir(job.clone());
    if job.join("cancelled").exists() {
        bail!("번역이 취소되었습니다");
    }

    let (provider, model, effort, skill, timeout) = resolve(root, req["provider"].as_str())?;
    let page_title = cut(req["page_title"].as_str().unwrap_or("").trim(), MAX_TITLE_BYTES);
    let page_url = cut(req["page_url"].as_str().unwrap_or("").trim(), MAX_URL_BYTES);
    let numbered: Vec<Value> = segments
        .iter()
        .enumerate()
        .map(|(i, s)| json!({"id": i + 1, "text": s}))
        .collect();
    let input = json!({
        "segments": numbered,
        "page_title": page_title,
        "page_url": page_url,
    });
    let prompt = format!("{}\n\n## INPUT\n\n```json\n{}\n```\n", skill.text, input);

    let deadline = Instant::now() + Duration::from_secs(LOCK_WAIT_SECS);
    let lock = loop {
        if job.join("cancelled").exists() {
            bail!("번역이 취소되었습니다");
        }
        match chat::ExecutionLock::acquire(root) {
            Ok(lock) => break lock,
            Err(_) if Instant::now() >= deadline => {
                bail!("다른 AI 작업이 진행 중이에요. 잠시 후 다시 시도해 주세요.");
            }
            Err(_) => thread::sleep(Duration::from_millis(150)),
        }
    };

    skills::log_usage(root, "manual", "browser-translate", &provider, &model, &job_id)?;
    skills::write_json(
        &job.join("state.json"),
        &json!({"state": "running", "kind": "translate"}),
    )?;
    let reply = providers::invoke(
        root,
        &job,
        &job.join("call"),
        &providers::Call {
            provider: &provider,
            model: Some(&model),
            effort: &effort,
            prompt: &prompt,
            schema: &skill.schema,
            images: &[],
            timeout: Duration::from_secs(timeout),
        },
    );
    drop(lock);
    let reply = reply?;
    anyhow::ensure!(
        reply.model == model,
        "공급자가 동의한 모델과 다른 모델로 응답했습니다"
    );
    let lines = align_lines(&segments, &reply.result["translations"])?;
    let translation = lines
        .iter()
        .filter_map(|item| item["translation"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let _ = providers::mark_success(root, &provider, &job_id);
    Ok(json!({
        "translation": translation,
        "lines": lines,
        "provider": provider,
        "model": model,
    }))
}

fn cancel(root: &Path, req: &Value) -> Result<Value> {
    let id = req["id"].as_str().context("id가 필요합니다")?;
    uuid::Uuid::parse_str(id).context("잘못된 번역 요청 ID")?;
    let job = root.join("jobs").join(id);
    if job.is_dir() {
        let _ = fs::write(job.join("cancelled"), b"1");
    }
    Ok(json!({"cancelled": true}))
}

pub fn handle(root: &Path, req: &Value) -> Result<Value> {
    match req["op"].as_str().unwrap_or("") {
        "translate.text" => translate_text(root, req),
        "translate.cancel" => cancel(root, req),
        op => bail!("지원하지 않는 번역 명령: {op}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_preserves_utf8_boundaries() {
        let s = "한글과 English";
        for limit in 0..=s.len() {
            let sliced = cut(s, limit);
            assert!(s.starts_with(sliced));
            assert!(sliced.len() <= limit);
        }
    }

    #[test]
    fn splits_academic_english_into_sentences_without_breaking_abbreviations() {
        let text = "As shown in Fig. 1 (Smith et al., 2024), the ratio is 3.14, e.g. high. \
                    Next sentence starts here! Does it split questions? Yes, it does.";
        let got = split_sentences(text);
        assert_eq!(
            got,
            vec![
                "As shown in Fig. 1 (Smith et al., 2024), the ratio is 3.14, e.g. high.",
                "Next sentence starts here!",
                "Does it split questions?",
                "Yes, it does.",
            ]
        );
    }

    #[test]
    fn splits_multiline_and_cookie_banner_paragraphs() {
        let text = "By accepting optional cookies, you consent to processing. Some third parties are outside the EEA.\nSee our privacy policy for more information.";
        let got = split_sentences(text);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], "By accepting optional cookies, you consent to processing.");
        assert_eq!(got[1], "Some third parties are outside the EEA.");
        assert_eq!(got[2], "See our privacy policy for more information.");
    }

    #[test]
    fn rejects_empty_and_oversized_text() {
        let dir = tempfile::tempdir().unwrap();
        assert!(handle(dir.path(), &json!({"op": "translate.text", "text": "   "})).is_err());
        let big = "a".repeat(MAX_TEXT_BYTES + 1);
        assert!(handle(dir.path(), &json!({"op": "translate.text", "text": big})).is_err());
    }

    #[test]
    fn cancel_writes_flag_only_for_valid_uuid_job() {
        let dir = tempfile::tempdir().unwrap();
        assert!(handle(dir.path(), &json!({"op": "translate.cancel", "id": "../bad"})).is_err());
        let id = uuid::Uuid::new_v4().to_string();
        let job = dir.path().join("jobs").join(&id);
        fs::create_dir_all(&job).unwrap();
        let res = handle(dir.path(), &json!({"op": "translate.cancel", "id": id})).unwrap();
        assert_eq!(res["cancelled"], true);
        assert!(job.join("cancelled").is_file());
    }
}
