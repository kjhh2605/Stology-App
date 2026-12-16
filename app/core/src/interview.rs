//! Oral interview over materials the learner picked in the tree.
//!
//! Code gathers and trims the material text, enforces the session limits, checks
//! that cited quotes really exist in the materials and renders the result note.
//! The provider only does what needs meaning: choosing the next question,
//! judging the answers (ADR-053) and reviewing how the spoken answers were
//! put (ADR-055). Speaking pace and pauses are measured by code.
use crate::{chat, knowledge, providers, skills, storage};
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

/// Materials one interview can take at once.
pub const MAX_MATERIALS: usize = 20;
/// Text sent with every call. Each material gets a fair share of it.
pub const MAX_SOURCE_BYTES: usize = 48 * 1024;
pub const MAX_QUESTIONS: usize = 8;
pub const MAX_SECONDS: i64 = 10 * 60;
/// A result still `finishing` after this long was cut off by quitting the app.
const FINISH_STALE_MINUTES: i64 = 30;
const MAX_ANSWER_BYTES: usize = 8 * 1024;
const MAX_QUESTION_CHARS: usize = 600;

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}
fn text<'a>(r: &'a Value, key: &str) -> Result<&'a str> {
    r[key].as_str().with_context(|| format!("{key}가 필요합니다"))
}

pub(crate) fn schema(c: &Connection) -> Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS interviews(id TEXT PRIMARY KEY,workspace TEXT NOT NULL,state TEXT NOT NULL,
complete INTEGER NOT NULL DEFAULT 0,materials TEXT NOT NULL,warnings TEXT NOT NULL DEFAULT '[]',source TEXT NOT NULL,
plan TEXT NOT NULL,transcript TEXT NOT NULL DEFAULT '[]',suggestion_id TEXT,created TEXT NOT NULL,updated TEXT NOT NULL);",
    )?;
    Ok(())
}
fn db(root: &Path) -> Result<Connection> {
    let c = chat::db(root)?;
    schema(&c)?;
    Ok(c)
}

/// Cut `text` to at most `limit` bytes on a character boundary.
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
/// Split `budget` so short materials keep everything and long ones share the rest evenly.
pub fn fair_shares(lengths: &[usize], budget: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..lengths.len()).collect();
    order.sort_by_key(|&i| lengths[i]);
    let mut shares = vec![0; lengths.len()];
    let (mut left, mut count) = (budget, lengths.len());
    for i in order {
        let share = lengths[i].min(left / count.max(1));
        shares[i] = share;
        left -= share;
        count -= 1;
    }
    shares
}

/// The readable text of one material, extracted on this Mac.
fn material_text(root: &Path, c: &Connection, d: &storage::Doc) -> Result<String> {
    if d.path.is_none() {
        return Ok(d.body.clone());
    }
    let path = storage::file_path(root, c, d)?;
    if d.kind == "md" {
        let bytes = storage::read_bytes(&path)?;
        return Ok(String::from_utf8(bytes).context("Markdown이 UTF-8이 아닙니다")?);
    }
    let extraction = knowledge::extract_text_only(root, &path)?;
    Ok(extraction
        .units
        .iter()
        .map(|u| u.text.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n"))
}

/// Materials in the order picked, trimmed to the budget, plus what the learner should know.
fn gather(root: &Path, workspace: &str, ids: &[String]) -> Result<(Vec<Value>, Vec<String>)> {
    anyhow::ensure!(!ids.is_empty(), "면접에 쓸 자료를 선택해 주세요");
    anyhow::ensure!(ids.len() <= MAX_MATERIALS, "자료는 한 번에 {MAX_MATERIALS}개까지 선택할 수 있어요");
    let c = storage::connect(root)?;
    let mut found = Vec::new();
    let mut warnings = Vec::new();
    for id in ids {
        let d = storage::document(&c, id)?;
        anyhow::ensure!(d.workspace_id == workspace, "다른 과목의 자료는 함께 쓸 수 없어요");
        match material_text(root, &c, &d) {
            Ok(body) if !body.trim().is_empty() => found.push((d, body)),
            Ok(_) => warnings.push(format!("‘{}’에서 읽을 글자가 없어 제외했어요", d.title)),
            Err(e) => warnings.push(format!("‘{}’을(를) 읽지 못해 제외했어요 · {e:#}", d.title)),
        }
    }
    anyhow::ensure!(!found.is_empty(), "선택한 자료에서 읽을 수 있는 글이 없어요");
    let lengths: Vec<usize> = found.iter().map(|(_, b)| b.len()).collect();
    let shares = fair_shares(&lengths, MAX_SOURCE_BYTES);
    let mut materials = Vec::new();
    for ((d, body), share) in found.iter().zip(shares) {
        let kept = cut(body, share);
        let truncated = kept.len() < body.len();
        if truncated {
            warnings.push(format!("‘{}’은(는) 길어서 앞부분 {}%만 보냈어요", d.title, kept.len() * 100 / body.len().max(1)));
        }
        materials.push(json!({"id":d.id,"title":d.title,"kind":d.kind,"text":kept,"truncated":truncated}));
    }
    Ok((materials, warnings))
}

fn route(root: &Path, requested: Option<&str>) -> Result<Value> {
    let selected = requested.filter(|p| !p.is_empty()).map(str::to_owned).or_else(|| {
        fs::read(root.join("provider.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["provider"].as_str().map(str::to_owned))
            .filter(|p| ["codex", "claude"].contains(&p.as_str()))
    });
    let base = selected.unwrap_or_else(|| "codex".into());
    anyhow::ensure!(["codex", "claude"].contains(&base.as_str()), "지원하지 않는 공급자");
    let settings = skills::settings(root);
    let provider = skills::helper_provider(&settings, "distill", &base).to_owned();
    let status = providers::status(root, &provider);
    anyhow::ensure!(status["installed"] == true, "공식 CLI가 없습니다. 연결에서 설치하세요.");
    anyhow::ensure!(status["logged_in"] == true, "공식 CLI에 구독 계정으로 로그인하세요.");
    let catalog = chat::usable_models(root, &provider)?;
    let mode = settings["organize_mode"].as_str().unwrap_or("auto");
    let route = skills::stage_plan_for(root, &provider, mode, &catalog, &["distill"])?["stages"]["distill"].clone();
    let model = route["model"].as_str().filter(|m| !m.is_empty()).context("면접에 쓸 모델이 없습니다")?;
    let ask = skills::load(root, "oral-interview", "")?;
    let report = skills::load(root, "oral-interview-report", "")?;
    let delivery = skills::load(root, "oral-interview-delivery", "")?;
    let timeout = skills::routing(root)?["timeouts_sec"]["distill"].as_u64().unwrap_or(300);
    Ok(json!({
        "provider": route["provider"].as_str().unwrap_or(&provider),
        "model": model,
        "effort": route["effort"].as_str().unwrap_or(""),
        "timeout": timeout,
        "ask": {"text": ask.text, "schema": ask.schema},
        "report": {"text": report.text, "schema": report.schema},
        "delivery": {"text": delivery.text, "schema": delivery.schema},
    }))
}

struct Session {
    id: String,
    workspace: String,
    state: String,
    complete: bool,
    materials: Vec<Value>,
    warnings: Value,
    plan: Value,
    transcript: Vec<Value>,
    suggestion: Option<String>,
    created: String,
}
fn load(c: &Connection, id: &str) -> Result<Session> {
    uuid::Uuid::parse_str(id).context("잘못된 면접 ID")?;
    c.query_row(
        "SELECT id,workspace,state,complete,source,warnings,plan,transcript,suggestion_id,created FROM interviews WHERE id=?1",
        [id],
        |r| {
            let parse = |s: String| serde_json::from_str::<Value>(&s).unwrap_or(Value::Null);
            Ok(Session {
                id: r.get(0)?,
                workspace: r.get(1)?,
                state: r.get(2)?,
                complete: r.get(3)?,
                materials: parse(r.get(4)?).as_array().cloned().unwrap_or_default(),
                warnings: parse(r.get(5)?),
                plan: parse(r.get(6)?),
                transcript: parse(r.get(7)?).as_array().cloned().unwrap_or_default(),
                suggestion: r.get(8)?,
                created: r.get(9)?,
            })
        },
    )
    .optional()?
    .context("면접을 찾을 수 없습니다")
}
fn elapsed(s: &Session) -> i64 {
    chrono::DateTime::parse_from_rfc3339(&s.created)
        .map(|t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds())
        .unwrap_or(0)
}
fn asked(s: &Session) -> usize {
    s.transcript.len()
}
/// What the screen shows. Material text stays in the engine.
fn view(s: &Session) -> Value {
    let materials: Vec<Value> = s
        .materials
        .iter()
        .map(|m| json!({"id":m["id"],"title":m["title"],"kind":m["kind"],"truncated":m["truncated"]}))
        .collect();
    let waiting = s.transcript.last().is_some_and(|t| t["answer"].is_null());
    json!({
        "id": s.id, "workspace_id": s.workspace, "state": s.state, "complete": s.complete,
        "materials": materials, "warnings": s.warnings, "transcript": s.transcript,
        "waiting_answer": waiting, "question_count": asked(s), "max_questions": MAX_QUESTIONS,
        "elapsed_sec": elapsed(s), "limit_sec": MAX_SECONDS,
        "provider": s.plan["provider"], "model": s.plan["model"], "suggestion_id": s.suggestion,
    })
}
fn save(c: &Connection, s: &Session) -> Result<()> {
    c.execute(
        "UPDATE interviews SET state=?2,complete=?3,transcript=?4,suggestion_id=?5,updated=?6 WHERE id=?1",
        params![s.id, s.state, s.complete, Value::Array(s.transcript.clone()).to_string(), s.suggestion, now()],
    )?;
    Ok(())
}
fn active(s: &Session) -> Result<()> {
    anyhow::ensure!(s.state == "active", "이미 끝난 면접이에요");
    Ok(())
}

/// One provider call with the session's frozen skill and model.
fn call(root: &Path, s: &Session, which: &str, request: Value, input: Value) -> Result<Value> {
    let plan = &s.plan;
    let provider = text(plan, "provider")?;
    let model = text(plan, "model")?;
    let skill = &plan[which];
    let prompt = format!(
        "{}\n\n## INPUT\n\n```json\n{}\n```\n\n## REQUEST\n\n{}\n",
        text(skill, "text")?,
        input,
        request
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    let lock = loop {
        match chat::ExecutionLock::acquire(root) {
            Ok(lock) => break lock,
            Err(e) if Instant::now() >= deadline => return Err(e),
            Err(_) => thread::sleep(Duration::from_millis(200)),
        }
    };
    let name = match which {
        "ask" => "oral-interview",
        "delivery" => "oral-interview-delivery",
        _ => "oral-interview-report",
    };
    skills::log_usage(root, "manual", name, provider, model, &s.id)?;
    let job_id = uuid::Uuid::new_v4().to_string();
    let job = root.join("jobs").join(&job_id);
    fs::create_dir_all(&job)?;
    // The provider runner records the child process in the job's state.
    skills::write_json(&job.join("state.json"), &json!({"state":"running","kind":"interview"}))?;
    let reply = providers::invoke(
        root,
        &job,
        &job.join("call"),
        &providers::Call {
            provider,
            model: Some(model),
            effort: plan["effort"].as_str().unwrap_or(""),
            prompt: &prompt,
            schema: &skill["schema"],
            images: &[],
            timeout: Duration::from_secs(plan["timeout"].as_u64().unwrap_or(300)),
        },
    );
    // The job folder holds copies of the materials; nothing needs them afterwards.
    let _ = fs::remove_dir_all(&job);
    drop(lock);
    let reply = reply?;
    anyhow::ensure!(reply.model == model, "공급자가 동의한 모델과 다른 모델로 응답했습니다");
    let _ = providers::mark_success(root, provider, &job_id);
    Ok(reply.result)
}
fn input(s: &Session) -> Value {
    let materials: Vec<Value> = s.materials.iter().map(|m| json!({"title":m["title"],"text":m["text"]})).collect();
    let transcript: Vec<Value> = s
        .transcript
        .iter()
        .enumerate()
        .map(|(i, t)| json!({"number":i+1,"question":t["question"],"concept":t["concept"],"kind":t["kind"],"answer":t["answer"]}))
        .collect();
    json!({"materials": materials, "transcript": transcript})
}
/// Spoken answers for the speaking review: what was said and code-measured pace.
fn delivery_input(transcript: &[Value]) -> Value {
    let answers: Vec<Value> = transcript
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let speech = t.get("speech").filter(|s| s.is_object())?;
            Some(json!({"number":i+1,"question":t["question"],"transcript":speech["text"],"metrics":speech_metrics(speech)}))
        })
        .collect();
    json!({"answers": answers})
}
fn spoken(transcript: &[Value]) -> usize {
    transcript.iter().filter(|t| t.get("speech").is_some_and(Value::is_object)).count()
}

/// The recording facts the dictation sent, checked before they are kept.
pub fn clean_speech(speech: &Value) -> Result<Option<Value>> {
    if speech.is_null() {
        return Ok(None);
    }
    let text = speech["text"].as_str().context("음성 답변의 전사가 없어요")?.trim();
    if text.is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(text.len() <= MAX_ANSWER_BYTES, "답변은 8KB 이내로 해 주세요");
    let seconds = speech["seconds"].as_f64().filter(|s| s.is_finite() && *s >= 0.).unwrap_or(0.).min(MAX_SECONDS as f64);
    let pauses = speech["pauses"].as_u64().unwrap_or(0).min(1000);
    Ok(Some(json!({"text": text, "seconds": (seconds * 10.).round() / 10., "pauses": pauses})))
}
/// Hangul syllables plus each run of Latin letters or digits, the way a word is said.
fn syllables(text: &str) -> usize {
    let mut count = 0;
    let mut in_word = false;
    for c in text.chars() {
        if ('\u{AC00}'..='\u{D7A3}').contains(&c) {
            count += 1;
            in_word = false;
        } else if c.is_ascii_alphanumeric() {
            if !in_word {
                count += 1;
            }
            in_word = true;
        } else {
            in_word = false;
        }
    }
    count
}
fn sentences(text: &str) -> usize {
    text.split(['.', '?', '!', '…', '\n']).filter(|s| s.chars().any(char::is_alphanumeric)).count()
}
/// Pace and pauses of one spoken answer. Filler words are not counted.
pub fn speech_metrics(speech: &Value) -> Value {
    let text = speech["text"].as_str().unwrap_or("");
    let seconds = speech["seconds"].as_f64().unwrap_or(0.);
    let per_minute = (seconds >= 3.).then(|| (syllables(text) as f64 * 60. / seconds).round() as u64);
    json!({
        "seconds": seconds,
        "syllables_per_minute": per_minute,
        "long_pauses": speech["pauses"].as_u64().unwrap_or(0),
        "sentences": sentences(text),
    })
}

/// Whether the session has reached a limit and should not ask again.
fn limits_reached(s: &Session) -> bool {
    asked(s) >= MAX_QUESTIONS || elapsed(s) >= MAX_SECONDS
}
/// Validate the provider's next question. `None` means the interview is over.
pub fn next_question(reply: &Value) -> Result<Option<Value>> {
    let done = reply["done"].as_bool().context("면접 응답에 done이 없습니다")?;
    let question = reply["question"].as_str().unwrap_or("").trim();
    if done || question.is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(question.chars().count() <= MAX_QUESTION_CHARS, "질문이 너무 깁니다");
    let kind = match reply["kind"].as_str() {
        Some("follow_up") => "follow_up",
        _ => "new",
    };
    let concept: String = reply["concept"].as_str().unwrap_or("").trim().chars().take(80).collect();
    Ok(Some(json!({"question": question, "concept": concept, "kind": kind, "answer": Value::Null})))
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
/// The quote without surrounding quotation marks or a copied list/heading marker,
/// which would otherwise turn it into markup in the note.
fn clean_quote(quote: &str) -> String {
    squash(quote.trim().trim_matches(['"', '“', '”', '‘', '’', '\'']).trim_start_matches(['-', '*', '#', '>', ' ']))
}
/// A quote counts only if it appears in a sent material, whitespace aside.
pub fn verified_quote(materials: &[Value], title: &str, quote: &str) -> Option<String> {
    let quote = clean_quote(quote);
    if quote.chars().count() < 4 {
        return None;
    }
    let contains = |m: &Value| squash(m["text"].as_str().unwrap_or("")).contains(&quote);
    let named = materials.iter().find(|m| m["title"] == title && contains(m));
    named
        .or_else(|| materials.iter().find(|m| contains(m)))
        .and_then(|m| m["title"].as_str())
        .map(str::to_owned)
}
fn status_label(status: &str) -> &'static str {
    match status {
        "explained" => "설명함",
        "partial" => "일부만",
        _ => "빠짐",
    }
}
fn evidence(materials: &[Value], item: &Value) -> String {
    let quote = item["quote"].as_str().unwrap_or("");
    if quote.trim().is_empty() {
        return String::new();
    }
    match verified_quote(materials, item["material"].as_str().unwrap_or(""), quote) {
        Some(title) => format!("\n  > {} — {title}", clean_quote(quote)),
        None => "\n  > (자료에서 근거 문장을 확인하지 못했어요)".into(),
    }
}
/// Question numbers the provider tied a concept to, kept only when they were really asked.
pub fn asked_in(item: &Value, asked: usize) -> Vec<usize> {
    let mut numbers: Vec<usize> = item["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .map(|n| n as usize)
        .filter(|n| (1..=asked).contains(n))
        .collect();
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}
/// Topics of the materials the interview did not reach, named once and never judged.
fn not_covered(report: &Value, judged: &[&Value]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in report["not_covered"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
        let taken = judged.iter().any(|c| c["name"].as_str().is_some_and(|n| n.trim() == name));
        if !name.is_empty() && !taken && !names.contains(&name) {
            names.push(name);
        }
    }
    names.truncate(8);
    names
}
fn structure_label(structure: &str) -> &'static str {
    match structure {
        "conclusion_first" => "결론 먼저",
        "conclusion_late" => "결론이 뒤에",
        _ => "결론이 흐림",
    }
}
/// The speaking review: measured pace for every spoken answer, then the provider's reading.
/// `review` is `None` when the review call failed.
fn render_delivery(review: Option<&Value>, transcript: &[Value]) -> String {
    let spoken: Vec<(usize, &Value)> =
        transcript.iter().enumerate().filter_map(|(i, t)| t.get("speech").filter(|s| s.is_object()).map(|s| (i + 1, s))).collect();
    let mut out = format!("\n## 말하기 점검\n\n> 말로 답한 질문 {}개의 전사를 기준으로 봤어요. 군말은 세지 않았어요.\n", spoken.len());
    if let Some(summary) = review.and_then(|r| r["summary"].as_str()).map(str::trim).filter(|t| !t.is_empty()) {
        out.push_str(&format!("\n{summary}\n"));
    }
    out.push_str("\n| 질문 | 말한 시간 | 빠르기 | 2초 넘게 멈춤 | 문장 |\n|---|---|---|---|---|\n");
    for (number, speech) in &spoken {
        let m = speech_metrics(speech);
        let seconds = m["seconds"].as_f64().unwrap_or(0.).round() as i64;
        let pace = m["syllables_per_minute"].as_u64().map(|p| format!("분당 {p}음절")).unwrap_or_else(|| "-".into());
        out.push_str(&format!(
            "| {number} | {}:{:02} | {pace} | {}번 | {} |\n",
            seconds / 60,
            seconds % 60,
            m["long_pauses"].as_u64().unwrap_or(0),
            m["sentences"].as_u64().unwrap_or(0)
        ));
    }
    let Some(review) = review else {
        out.push_str("\n말투와 짜임 점검은 만들지 못했어요. 위 수치만 남겨요.\n");
        return out;
    };
    let habits: Vec<&str> = review["habits"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::trim).filter(|h| !h.is_empty()).collect();
    if !habits.is_empty() {
        out.push_str("\n### 자주 보인 습관\n\n");
        for h in habits.iter().take(3) {
            out.push_str(&format!("- {h}\n"));
        }
    }
    let numbers: Vec<usize> = spoken.iter().map(|(n, _)| *n).collect();
    let mut answers: Vec<&Value> = review["answers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["number"].as_u64().is_some_and(|n| numbers.contains(&(n as usize))))
        .collect();
    answers.sort_by_key(|a| a["number"].as_u64());
    answers.dedup_by_key(|a| a["number"].as_u64());
    if !answers.is_empty() {
        out.push_str("\n### 질문별\n\n");
        for a in answers {
            out.push_str(&format!(
                "- **질문 {}** · {} — {}\n",
                a["number"].as_u64().unwrap_or(0),
                structure_label(a["structure"].as_str().unwrap_or("")),
                a["note"].as_str().unwrap_or("").trim()
            ));
            if let Some(rewrite) = a["rewrite"].as_str().map(str::trim).filter(|r| !r.is_empty()) {
                out.push_str(&format!("  > 이렇게 시작해 보세요: {rewrite}\n"));
            }
        }
    }
    out
}
/// The result note, written by code from the provider's structured evaluation.
/// `delivery` is `None` when no answer was spoken, `Some(None)` when its review failed.
pub fn render(report: &Value, delivery: Option<Option<&Value>>, materials: &[Value], transcript: &[Value], date: &str) -> String {
    let titles: Vec<&str> = materials.iter().filter_map(|m| m["title"].as_str()).collect();
    let mut out = format!(
        "> 구술 면접 · {date} · 질문 {}개 · 자료: {}\n\n## 요약\n\n{}\n",
        transcript.len(),
        titles.join(", "),
        report["summary"].as_str().unwrap_or("").trim()
    );
    // Only concepts tied to a question that was asked are judged.
    let concepts: Vec<&Value> = report["concepts"].as_array().into_iter().flatten().filter(|c| !asked_in(c, transcript.len()).is_empty()).collect();
    if !concepts.is_empty() {
        out.push_str("\n## 개념별 점검\n");
        for status in ["missing", "partial", "explained"] {
            let group: Vec<&&Value> = concepts.iter().filter(|c| c["status"] == status).collect();
            if group.is_empty() {
                continue;
            }
            out.push_str(&format!("\n### {}\n\n", status_label(status)));
            for c in group {
                let asked = asked_in(c, transcript.len()).iter().map(|n| format!("질문 {n}")).collect::<Vec<_>>().join(", ");
                out.push_str(&format!(
                    "- **{}** ({asked}) — {}{}\n",
                    c["name"].as_str().unwrap_or("").trim(),
                    c["note"].as_str().unwrap_or("").trim(),
                    evidence(materials, c)
                ));
            }
        }
    }
    let skipped = not_covered(report, &concepts);
    if !skipped.is_empty() {
        out.push_str(&format!("\n이번 면접에서 다루지 않은 주제: {}\n", skipped.join(", ")));
    }
    let wrong = report["misconceptions"].as_array().cloned().unwrap_or_default();
    if !wrong.is_empty() {
        out.push_str("\n## 바로잡을 내용\n\n");
        for m in &wrong {
            out.push_str(&format!(
                "- 말한 내용: {}\n  자료 기준: {}{}\n",
                m["said"].as_str().unwrap_or("").trim(),
                m["correction"].as_str().unwrap_or("").trim(),
                evidence(materials, m)
            ));
        }
    }
    let questions: Vec<&str> = report["review_questions"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !questions.is_empty() {
        out.push_str("\n## 다음에 다시 답해 볼 질문\n\n");
        for (i, q) in questions.iter().enumerate() {
            out.push_str(&format!("{}. {}\n", i + 1, q.trim()));
        }
    }
    if let Some(review) = delivery {
        out.push_str(&render_delivery(review, transcript));
    }
    out.push_str("\n## 면접 기록\n");
    for (i, t) in transcript.iter().enumerate() {
        let spoken = t.get("speech").is_some_and(Value::is_object);
        out.push_str(&format!(
            "\n**질문 {}.** {}{}\n\n{}\n",
            i + 1,
            t["question"].as_str().unwrap_or(""),
            if spoken { " (말로 답함)" } else { "" },
            t["answer"].as_str().map(|a| format!("> {}", a.trim().replace('\n', "\n> "))).unwrap_or_else(|| "> (답하지 않음)".into())
        ));
    }
    out
}
fn clean_title(title: &str) -> String {
    let cleaned: String = title
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() || "/\\:".contains(c) { ' ' } else { c })
        .collect();
    let cleaned: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
    if cleaned.is_empty() { "구술 면접 점검".into() } else { cleaned }
}

pub fn handle(root: &Path, r: &Value) -> Result<Value> {
    let c = db(root)?;
    match text(r, "op")? {
        "interview.start" => {
            let w = text(r, "workspace_id")?;
            uuid::Uuid::parse_str(w).context("잘못된 과목 ID")?;
            let ids: Vec<String> = r["material_ids"]
                .as_array()
                .context("material_ids가 필요합니다")?
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            let (materials, warnings) = gather(root, w, &ids)?;
            let plan = route(root, r["provider"].as_str())?;
            // An interview left open when the app closed is not resumed; drop its copied text.
            c.execute("UPDATE interviews SET state='abandoned',source='[]',updated=?2 WHERE workspace=?1 AND state='active'", params![w, now()])?;
            // A result being made keeps running in the background. One left far behind
            // (the app quit while it ran) only holds copied text.
            let stale = (chrono::Utc::now() - chrono::Duration::minutes(FINISH_STALE_MINUTES)).to_rfc3339();
            c.execute("UPDATE interviews SET state='abandoned',source='[]',updated=?2 WHERE state='finishing' AND updated<?1", params![stale, now()])?;
            let id = uuid::Uuid::new_v4().to_string();
            c.execute(
                "INSERT INTO interviews(id,workspace,state,materials,warnings,source,plan,created,updated) VALUES(?1,?2,'active',?3,?4,?5,?6,?7,?7)",
                params![
                    id,
                    w,
                    json!(materials.iter().map(|m| json!({"id":m["id"],"title":m["title"]})).collect::<Vec<_>>()).to_string(),
                    json!(warnings).to_string(),
                    Value::Array(materials).to_string(),
                    plan.to_string(),
                    now()
                ],
            )?;
            Ok(view(&load(&c, &id)?))
        }
        "interview.get" => Ok(view(&load(&c, text(r, "id")?)?)),
        "interview.ask" => {
            let mut s = load(&c, text(r, "id")?)?;
            active(&s)?;
            anyhow::ensure!(!s.transcript.last().is_some_and(|t| t["answer"].is_null()), "먼저 지금 질문에 답해 주세요");
            if s.complete || limits_reached(&s) {
                s.complete = true;
                save(&c, &s)?;
                return Ok(view(&s));
            }
            let request = json!({"question_number": asked(&s) + 1, "remaining_questions": MAX_QUESTIONS - asked(&s), "max_questions": MAX_QUESTIONS});
            let reply = call(root, &s, "ask", request, input(&s))?;
            // Reload: the learner may have ended the interview while the provider answered.
            let mut fresh = load(&c, &s.id)?;
            active(&fresh)?;
            match next_question(&reply)? {
                Some(q) if fresh.transcript.len() == s.transcript.len() => fresh.transcript.push(q),
                Some(_) => {}
                None => fresh.complete = true,
            }
            save(&c, &fresh)?;
            s = fresh;
            Ok(view(&s))
        }
        "interview.answer" => {
            let mut s = load(&c, text(r, "id")?)?;
            active(&s)?;
            let answer = text(r, "answer")?.trim();
            anyhow::ensure!(!answer.is_empty(), "답변이 비어 있어요");
            anyhow::ensure!(answer.len() <= MAX_ANSWER_BYTES, "답변은 8KB 이내로 해 주세요");
            let speech = clean_speech(&r["speech"])?;
            let last = s.transcript.last_mut().filter(|t| t["answer"].is_null()).context("답할 질문이 없어요")?;
            last["answer"] = json!(answer);
            if let Some(speech) = speech {
                last["speech"] = speech;
            }
            if limits_reached(&s) {
                s.complete = true;
            }
            save(&c, &s)?;
            Ok(view(&s))
        }
        "interview.finish" => {
            let mut s = load(&c, text(r, "id")?)?;
            if let Some(id) = &s.suggestion {
                return Ok(json!({"suggestion_id": id, "session": view(&s)}));
            }
            anyhow::ensure!(["active", "finishing"].contains(&s.state.as_str()), "이미 끝난 면접이에요");
            // From here the interview runs on without its screen; a new one may start meanwhile.
            // Saving also refreshes `updated`, so a retry is not taken for a stale result.
            s.state = "finishing".into();
            save(&c, &s)?;
            // An unanswered last question is not evaluated.
            if s.transcript.last().is_some_and(|t| t["answer"].is_null()) {
                s.transcript.pop();
            }
            anyhow::ensure!(!s.transcript.is_empty(), "답한 질문이 없어 결과를 만들 수 없어요");
            let report = call(root, &s, "report", json!({"questions_answered": s.transcript.len()}), input(&s))?;
            anyhow::ensure!(report["summary"].as_str().is_some_and(|t| !t.trim().is_empty()), "면접 결과가 비어 있어요");
            // The speaking review is extra: if it fails, the result still keeps the measured pace.
            let delivery = if spoken(&s.transcript) == 0 || s.plan["delivery"].is_null() {
                None
            } else {
                let request = json!({"spoken_answers": spoken(&s.transcript)});
                Some(call(root, &s, "delivery", request, delivery_input(&s.transcript)).ok())
            };
            let date = chrono::Local::now().format("%Y-%m-%d").to_string();
            let body = render(&report, delivery.as_ref().map(Option::as_ref), &s.materials, &s.transcript, &date);
            let title = clean_title(report["title"].as_str().unwrap_or(""));
            let suggestion = uuid::Uuid::new_v4().to_string();
            let tx = c.unchecked_transaction()?;
            let fresh = load(&tx, &s.id)?;
            anyhow::ensure!(fresh.state == "finishing", "면접 결과 만들기를 취소했어요");
            tx.execute(
                "INSERT INTO suggestions(id,workspace,provider,model,skill,state,title,body,kind,signal,created,updated) VALUES(?1,?2,?3,?4,'oral-interview-report','draft',?5,?6,'learning','interview',?7,?7)",
                params![suggestion, s.workspace, s.plan["provider"].as_str(), s.plan["model"].as_str(), title, body.trim(), now()],
            )?;
            s.state = "finished".into();
            s.complete = true;
            s.suggestion = Some(suggestion.clone());
            save(&tx, &s)?;
            // The note keeps what matters; the copied material text is not kept.
            tx.execute("UPDATE interviews SET source='[]' WHERE id=?1", [&s.id])?;
            tx.commit()?;
            Ok(json!({"suggestion_id": suggestion, "session": view(&s)}))
        }
        "interview.cancel" => {
            let id = text(r, "id")?;
            uuid::Uuid::parse_str(id).context("잘못된 면접 ID")?;
            c.execute("UPDATE interviews SET state='cancelled',source='[]',updated=?2 WHERE id=?1 AND state IN ('active','finishing')", params![id, now()])?;
            Ok(json!({"cancelled": true}))
        }
        _ => bail!("지원하지 않는 면접 명령"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_materials_keep_everything_and_long_ones_share_the_rest() {
        assert_eq!(fair_shares(&[10, 1000, 1000], 210), vec![10, 100, 100]);
        assert_eq!(fair_shares(&[5, 6], 100), vec![5, 6]);
        let shares = fair_shares(&[300, 50, 300, 300], 650);
        assert_eq!(shares, vec![200, 50, 200, 200]);
        assert!(fair_shares(&[7, 9, 1_000_000], MAX_SOURCE_BYTES).iter().sum::<usize>() <= MAX_SOURCE_BYTES);
    }
    #[test]
    fn cutting_never_splits_a_korean_syllable() {
        let t = "광합성은 빛";
        for limit in 0..=t.len() {
            assert!(t.starts_with(cut(t, limit)));
            assert!(cut(t, limit).len() <= limit);
        }
    }
    #[test]
    fn next_question_is_validated() {
        let q = next_question(&json!({"question":" 광합성을 설명해 보세요 ","concept":"광합성","kind":"follow_up","done":false})).unwrap().unwrap();
        assert_eq!(q["question"], "광합성을 설명해 보세요");
        assert_eq!(q["kind"], "follow_up");
        assert!(q["answer"].is_null());
        assert!(next_question(&json!({"question":"","concept":"","kind":"new","done":true})).unwrap().is_none());
        assert!(next_question(&json!({"question":"x".repeat(601),"concept":"","kind":"new","done":false})).is_err());
        assert!(next_question(&json!({"question":"?"})).is_err());
    }
    #[test]
    fn quotes_are_kept_only_when_they_exist_in_the_materials() {
        let materials = vec![
            json!({"title":"세포와 에너지","text":"미토콘드리아는 세포 호흡을 통해\nATP를 생성하는 세포 소기관이다."}),
            json!({"title":"효소","text":"효소는 활성화 에너지를 낮춘다."}),
        ];
        assert_eq!(verified_quote(&materials, "세포와 에너지", "세포 호흡을 통해 ATP를 생성").as_deref(), Some("세포와 에너지"));
        // Wrong title, real quote: credited to the material that has it.
        assert_eq!(verified_quote(&materials, "세포와 에너지", "“활성화 에너지를 낮춘다”").as_deref(), Some("효소"));
        assert_eq!(verified_quote(&materials, "효소", "효소는 반응을 멈춘다"), None);
        assert_eq!(verified_quote(&materials, "효소", "효소"), None);
    }
    #[test]
    fn the_note_groups_concepts_and_marks_unverified_evidence() {
        let materials = vec![json!({"title":"효소","text":"효소는 활성화 에너지를 낮춘다."})];
        let report = json!({"title":"효소 점검","summary":"핵심은 설명했어요.","concepts":[
            {"name":"활성화 에너지","status":"partial","note":"정의가 흐렸어요.","material":"효소","quote":"활성화 에너지를 낮춘다","questions":[1]},
            {"name":"기질 특이성","status":"missing","note":"다시 보세요.","material":"효소","quote":"효소는 열쇠와 자물쇠다","questions":[1]}],
            "not_covered":[],"misconceptions":[],"review_questions":["효소는 무엇을 낮추나요?"]});
        let transcript = vec![json!({"question":"효소가 뭔가요?","answer":"반응을 빠르게 해요"})];
        let body = render(&report, None, &materials, &transcript, "2026-12-02");
        assert!(body.find("### 빠짐").unwrap() < body.find("### 일부만").unwrap());
        assert!(body.contains("> 활성화 에너지를 낮춘다 — 효소"));
        let listed = json!({"concepts":[{"name":"x","status":"partial","note":"n","material":"효소","quote":"- 효소는 활성화 에너지를","questions":[1]}],"summary":"s"});
        assert!(render(&listed, None, &materials, &transcript, "d").contains("  > 효소는 활성화 에너지를 — 효소"));
        assert!(body.contains("근거 문장을 확인하지 못했어요"));
        assert!(body.contains("1. 효소는 무엇을 낮추나요?"));
        assert!(body.contains("**질문 1.** 효소가 뭔가요?\n\n> 반응을 빠르게 해요"));
        assert!(!body.contains("바로잡을 내용"));
        assert!(!body.contains("말하기 점검"));
    }
    #[test]
    fn only_asked_concepts_are_judged_and_the_rest_is_named_once() {
        let materials = vec![json!({"title":"효소","text":"효소는 활성화 에너지를 낮춘다."})];
        let transcript = vec![
            json!({"question":"효소가 뭔가요?","answer":"촉매예요"}),
            json!({"question":"왜 빨라지죠?","answer":"모르겠어요"}),
        ];
        let report = json!({"summary":"s","concepts":[
            {"name":"촉매","status":"explained","note":"좋아요.","material":"효소","quote":"","questions":[1]},
            {"name":"활성화 에너지","status":"missing","note":"다시 보세요.","material":"효소","quote":"","questions":[2,2,9]},
            {"name":"기질 특이성","status":"missing","note":"묻지 않음","material":"효소","quote":"","questions":[]},
            {"name":"최적 온도","status":"missing","note":"묻지 않음","material":"효소","quote":"","questions":[5]},
            {"name":"보조 인자","status":"missing","note":"묻지 않음","material":"효소","quote":""}],
            "not_covered":["기질 특이성"," 최적  온도 ","촉매","기질 특이성"]});
        let body = render(&report, None, &materials, &transcript, "d");
        assert!(body.contains("- **촉매** (질문 1) — 좋아요."));
        assert!(body.contains("- **활성화 에너지** (질문 2) — 다시 보세요."));
        assert!(!body.contains("묻지 않음"));
        assert!(body.contains("\n이번 면접에서 다루지 않은 주제: 기질 특이성, 최적 온도\n"));
        assert_eq!(asked_in(&json!({"questions":[3,1,1,0]}), 2), vec![1]);
    }
    #[test]
    fn spoken_answers_get_measured_pace_and_the_review() {
        let speech = clean_speech(&json!({"text":" 효소는 반응을 빠르게 합니다. 그래서 GPU처럼 병렬로! ","seconds":12.04,"pauses":2})).unwrap().unwrap();
        assert_eq!(speech["seconds"], 12.0);
        let m = speech_metrics(&speech);
        // 효소는 반응을 빠르게 합니다(12) 그래서(3) GPU(1) 처럼(2) 병렬로(3) = 21 syllables in 12 s.
        assert_eq!(m["syllables_per_minute"], 105);
        assert_eq!((m["long_pauses"].clone(), m["sentences"].clone()), (json!(2), json!(2)));
        assert!(speech_metrics(&json!({"text":"네","seconds":1.0}))["syllables_per_minute"].is_null());
        assert!(clean_speech(&Value::Null).unwrap().is_none());
        assert!(clean_speech(&json!({"text":"  "})).unwrap().is_none());
        assert_eq!(clean_speech(&json!({"text":"a","seconds":-3,"pauses":"x"})).unwrap().unwrap()["seconds"], 0.0);

        let transcript = vec![
            json!({"question":"효소가 뭔가요?","answer":"효소는 반응을 빠르게 합니다.","speech":speech}),
            json!({"question":"조건은?","answer":"온도요"}),
        ];
        let input = delivery_input(&transcript);
        assert_eq!(input["answers"].as_array().unwrap().len(), 1);
        assert_eq!(input["answers"][0]["number"], 1);
        let report = json!({"summary":"s","concepts":[]});
        let review = json!({"summary":"결론부터 말하는 편이에요.","habits":["문장을 짧게 끊어요"],
            "answers":[{"number":1,"structure":"conclusion_first","note":"첫 문장이 답이에요.","rewrite":"효소는 촉매입니다."},
                       {"number":2,"structure":"no_conclusion","note":"글로 쓴 답","rewrite":""}]});
        let body = render(&report, Some(Some(&review)), &[], &transcript, "d");
        assert!(body.contains("## 말하기 점검\n\n> 말로 답한 질문 1개"));
        assert!(body.contains("| 1 | 0:12 | 분당 105음절 | 2번 | 2 |"));
        assert!(body.contains("- **질문 1** · 결론 먼저 — 첫 문장이 답이에요.\n  > 이렇게 시작해 보세요: 효소는 촉매입니다."));
        assert!(!body.contains("글로 쓴 답"));
        assert!(body.find("## 말하기 점검").unwrap() < body.find("## 면접 기록").unwrap());
        assert!(body.contains("**질문 1.** 효소가 뭔가요? (말로 답함)"));
        assert!(body.contains("**질문 2.** 조건은?\n"));
        let failed = render(&report, Some(None), &[], &transcript, "d");
        assert!(failed.contains("| 1 | 0:12 |") && failed.contains("점검은 만들지 못했어요"));
    }
    #[test]
    fn answers_need_an_open_question_and_finished_interviews_are_frozen() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let c = db(root).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let ws = uuid::Uuid::new_v4().to_string();
        let transcript = json!([{"question":"설명해 보세요","concept":"광합성","kind":"new","answer":null}]);
        c.execute("INSERT INTO interviews(id,workspace,state,materials,source,plan,transcript,created,updated) VALUES(?1,?2,'active','[]','[]','{}',?3,?4,?4)", params![id, ws, transcript.to_string(), now()]).unwrap();
        // A pending question blocks the next one; nothing is sent.
        assert!(handle(root, &json!({"op":"interview.ask","id":id})).unwrap_err().to_string().contains("답해"));
        assert!(handle(root, &json!({"op":"interview.answer","id":id,"answer":"  "})).is_err());
        let spoken = json!({"text":"빛으로 포도당을 만들어요","seconds":4.2,"pauses":0});
        let v = handle(root, &json!({"op":"interview.answer","id":id,"answer":"빛으로 포도당을 만들어요","speech":spoken})).unwrap();
        assert_eq!(v["transcript"][0]["answer"], "빛으로 포도당을 만들어요");
        assert_eq!(v["transcript"][0]["speech"]["seconds"], 4.2);
        assert_eq!(v["waiting_answer"], false);
        assert!(handle(root, &json!({"op":"interview.answer","id":id,"answer":"또"})).is_err());
        handle(root, &json!({"op":"interview.cancel","id":id})).unwrap();
        assert!(handle(root, &json!({"op":"interview.answer","id":id,"answer":"x"})).is_err());
        let source: String = c.query_row("SELECT source FROM interviews WHERE id=?1", [&id], |r| r.get(0)).unwrap();
        assert_eq!(source, "[]");
    }
    #[test]
    fn limits_end_the_interview_without_calling_the_provider() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let c = db(root).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let answered: Vec<Value> = (0..MAX_QUESTIONS).map(|i| json!({"question":format!("q{i}"),"concept":"","kind":"new","answer":"a"})).collect();
        c.execute("INSERT INTO interviews(id,workspace,state,materials,source,plan,transcript,created,updated) VALUES(?1,'w','active','[]','[]','{}',?2,?3,?3)", params![id, Value::Array(answered).to_string(), now()]).unwrap();
        let v = handle(root, &json!({"op":"interview.ask","id":id})).unwrap();
        assert_eq!(v["complete"], true);
        assert_eq!(v["question_count"], MAX_QUESTIONS);
    }
    #[test]
    fn gathering_trims_to_the_budget_and_rejects_other_subjects() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let call = |v: Value| storage::handle(root, &v).unwrap();
        let w = call(json!({"op":"workspace.create","name":"생물"}))["id"].as_str().unwrap().to_owned();
        let other = call(json!({"op":"workspace.create","name":"화학"}))["id"].as_str().unwrap().to_owned();
        let src = dir.path().join("src");
        fs::create_dir_all(&src).unwrap();
        let import = |ws: &str, name: &str, body: &str| {
            let p = src.join(name);
            fs::write(&p, body).unwrap();
            call(json!({"op":"material.import","workspace_id":ws,"path":p}))["id"].as_str().unwrap().to_owned()
        };
        let short = import(&w, "짧은.md", "# 효소\n\n효소는 활성화 에너지를 낮춘다.");
        let long = import(&w, "긴.md", &"광합성 ".repeat(20_000));
        let empty = import(&w, "빈.md", "   \n");
        let elsewhere = import(&other, "남의.md", "산화 환원");
        let (materials, warnings) = gather(root, &w, &[short.clone(), long.clone(), empty]).unwrap();
        assert_eq!(materials.len(), 2);
        assert_eq!(materials[0]["truncated"], false);
        assert_eq!(materials[1]["truncated"], true);
        let total: usize = materials.iter().map(|m| m["text"].as_str().unwrap().len()).sum();
        assert!(total <= MAX_SOURCE_BYTES);
        assert!(warnings.iter().any(|w| w.contains("빈")));
        assert!(warnings.iter().any(|w| w.contains("긴") && w.contains('%')));
        assert!(gather(root, &w, &[short, elsewhere]).is_err());
        assert!(gather(root, &w, &[]).is_err());
    }
}
