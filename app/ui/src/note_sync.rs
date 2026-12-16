//! Saving the open note and following its file.
//!
//! A stored note's file is the canonical copy. A save carries the text the
//! file held when the app last read or wrote it, and the core merges what
//! another program wrote since then. When the file changes outside, the
//! editor takes the change in and keeps what is being written here.
use super::*;
use stology_core::merge::{merge3, Merged};

/// Writing pauses this long before it is saved.
const SAVE_IDLE: Duration = Duration::from_millis(750);
/// Writing that never pauses is saved at least this often.
const SAVE_MAX_WAIT: Duration = Duration::from_secs(5);
const FILE_CHECK: Duration = Duration::from_secs(1);
/// Seconds the status line keeps saying what happened to the file. `작성 중…`
/// and `이 Mac에 저장됨` would otherwise replace it within a second.
const NOTICE: u64 = 6;

pub struct NoteFile {
    /// The text the file held when the app last read or wrote it.
    saved_text: String,
    /// The file's modification time and size seen then.
    stamp: Option<(std::time::SystemTime, u64)>,
    checked_at: Instant,
    /// The file was gone at the last look; said once.
    missing: bool,
    /// The file holds text the editor has not taken in yet.
    recheck: bool,
    was_key: bool,
    /// A save running on a worker thread: its answer, the text it carries
    /// and the document it belongs to.
    job: Option<(mpsc::Receiver<Result<Value, String>>, String, Value)>,
    /// When the unsaved changes began.
    dirty_since: Option<Instant>,
    /// Saves that failed in a row, when the next automatic one may run, and why.
    failures: u32,
    retry_at: Option<Instant>,
    error: String,
    /// What happened to the file, and until when the status line keeps saying it.
    notice: Option<(String, Instant)>,
}

impl NoteFile {
    pub fn new() -> Self {
        Self {
            saved_text: String::new(),
            stamp: None,
            checked_at: Instant::now(),
            missing: false,
            recheck: false,
            was_key: false,
            job: None,
            dirty_since: None,
            failures: 0,
            retry_at: None,
            error: String::new(),
            notice: None,
        }
    }
    /// Unsaved changes exist from now on, if they did not already.
    pub fn changed(&mut self, at: Instant) {
        self.dirty_since.get_or_insert(at);
    }
    /// The last save was refused.
    fn failed(&self) -> bool {
        self.failures > 0
    }
}

fn file_stamp(path: &str) -> Option<(std::time::SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl State {
    unsafe fn file_notice(&mut self, (notice, seconds): (String, u64)) {
        self.set_status(&notice);
        self.file.notice = Some((notice, Instant::now() + Duration::from_secs(seconds)));
    }

    /// Why a command in the note did nothing, said for a few seconds.
    pub unsafe fn say_editor_notice(&mut self) {
        if let Some(notice) = editor::take_notice() {
            self.file_notice((notice, 4));
        }
    }

    /// The status line while writing and after a save, unless a notice about
    /// the file is still due.
    pub unsafe fn writing_status(&mut self, plain: &str) {
        match self.file.notice.take() {
            Some((notice, until)) if Instant::now() < until => {
                self.set_status(&notice);
                self.file.notice = Some((notice, until));
            }
            _ => self.set_status(plain),
        }
    }

    /// A document was just put in the editor: its text is what the file holds.
    pub unsafe fn note_loaded(&mut self) {
        self.file = NoteFile::new();
        self.file.saved_text = self.last_text.clone();
        self.file.stamp = self.document.as_ref().and_then(|d| d["absolute_path"].as_str()).and_then(file_stamp);
        self.file.was_key = self._window.isKeyWindow();
    }

    fn save_request(&self, body: &str) -> Option<Value> {
        let (d, ws) = (self.document.as_ref()?, self.workspace.as_ref()?);
        Some(if d["kind"] == "draft" {
            json!({"op":"draft.update","workspace_id":ws,"id":d["id"],"body":body,"expected_version":d["version"]})
        } else {
            json!({"op":"note.update","workspace_id":ws,"id":d["id"],"body":body,"base":self.file.saved_text})
        })
    }

    /// The timed save. It leaves the text view alone, so a syllable being
    /// composed is not committed under the input method: what is on screen is
    /// saved as it stands. A stored note or draft is written on a worker
    /// thread and writing goes on meanwhile.
    pub unsafe fn autosave(&mut self) {
        self.finish_save(false);
        if !self.dirty {
            self.file.dirty_since = None;
            return;
        }
        if self.file.job.is_some() || self.file.retry_at.is_some_and(|at| Instant::now() < at) {
            return;
        }
        let overdue = self.file.dirty_since.is_some_and(|since| since.elapsed() > SAVE_MAX_WAIT);
        if self.edited_at.elapsed() <= SAVE_IDLE && !overdue {
            return;
        }
        if self.editing_suggestion().is_some() || self.document.is_none() {
            // The first save names a draft and a suggestion is small: both wait.
            self.save_now();
            return;
        }
        let body = self.last_text.clone();
        let (Some(request), Some(id)) = (self.save_request(&body), self.document.as_ref().map(|d| d["id"].clone())) else {
            return;
        };
        let (sender, result) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(rpc(request));
        });
        self.file.job = Some((result, body, id));
    }

    /// Take the answer of the save on the worker thread; `wait` blocks until
    /// it is in. False when that save failed.
    pub unsafe fn finish_save(&mut self, wait: bool) -> bool {
        let Some((result, body, id)) = self.file.job.take() else {
            return true;
        };
        let lost = || Err("저장 작업이 응답하지 않았습니다".to_owned());
        let answer = if wait {
            result.recv().unwrap_or_else(|_| lost())
        } else {
            match result.try_recv() {
                Ok(answer) => answer,
                Err(mpsc::TryRecvError::Empty) => {
                    self.file.job = Some((result, body, id));
                    return true;
                }
                Err(mpsc::TryRecvError::Disconnected) => lost(),
            }
        };
        // An answer for a document that is no longer open changes nothing here.
        if self.snapshot || self.document.as_ref().map(|d| &d["id"]) != Some(&id) {
            return true;
        }
        self.saved(answer, body)
    }

    /// Save what the editor holds and wait for the answer.
    pub unsafe fn save_now(&mut self) -> bool {
        let Some(ws) = self.workspace.clone() else {
            return false;
        };
        let body = self.last_text.clone();
        if body.trim().is_empty() && self.document.is_none() {
            self.dirty = false;
            return true;
        }
        if let Some(doc) = self.editing_suggestion() {
            if body.trim().is_empty() {
                self.set_status("저장 실패 · 초안 내용을 입력해 주세요");
                return false;
            }
            return match rpc(json!({"op":"distill.update","id":doc["id"],"title":doc["title"],"body":body})) {
                Ok(_) => {
                    self.dirty = false;
                    self.set_status("정리 제안 초안에 저장됨");
                    true
                }
                Err(e) => {
                    self.set_status(&format!("저장 실패 · {e}"));
                    false
                }
            };
        }
        let request = self
            .save_request(&body)
            .unwrap_or_else(|| json!({"op":"draft.create","workspace_id":ws,"body":body}));
        self.saved(rpc(request), body)
    }

    /// Take in the answer to a save of `body`.
    unsafe fn saved(&mut self, answer: Result<Value, String>, body: String) -> bool {
        let mut d = match answer {
            Ok(d) => d,
            Err(e) => {
                // Do not hammer a save that keeps failing: 5 seconds, doubling to a minute.
                self.file.failures += 1;
                let wait = (5u64 << (self.file.failures - 1).min(4)).min(60);
                self.file.retry_at = Some(Instant::now() + Duration::from_secs(wait));
                self.set_status(&format!("저장 실패 · {e} · 쓴 내용은 편집기에 남아 있습니다"));
                self.file.error = e;
                return false;
            }
        };
        self.file.failures = 0;
        self.file.retry_at = None;
        let refresh_drafts = self.document.as_ref().is_none_or(|d| d["kind"] == "draft");
        let state_before = self.document.as_ref().map(|d| strv(d, "analysis_state"));
        // 자료 트리의 상태와 과목 정리 줄의 `정리 필요` 수는 이 노트의 상태를 센다.
        let state_turned = d["id"].is_string() && state_before.as_deref() != Some(d["analysis_state"].as_str().unwrap_or(""));
        let mut notice = None;
        self.file.saved_text = body.clone();
        if d["id"].is_string() {
            if self.document.is_none() && self.blank_title != "제목 없음" {
                match rpc(json!({"op":"draft.rename","id":d["id"],"title":self.blank_title,"expected_version":d["version"]})) {
                    Ok(renamed) => d = renamed,
                    Err(e) => {
                        self.document = Some(d);
                        self.set_status(&e);
                        return false;
                    }
                }
            }
            if d["kind"] == "md" {
                self.file.stamp = d["absolute_path"].as_str().and_then(file_stamp);
                self.file.missing = false;
                if d["recreated"] == true {
                    notice = Some(("노트 파일이 없어져 원래 자리에 다시 만들었습니다".to_owned(), NOTICE));
                }
                if d["merged"] == true {
                    // The file held changes made outside; the answer has them.
                    // The text is not replaced under a composing input method
                    // or an open table cell, which writes back to the place it
                    // was opened at: `follow_file` takes them in afterwards.
                    let marked: bool = msg_send![&self.text, hasMarkedText];
                    if marked || editor::table_cell_is_editing(&self.text) {
                        self.file.recheck = true;
                    } else {
                        self.absorb(strv(&d, "body"));
                    }
                }
                let conflicts = d["conflicts"].as_u64().unwrap_or(0);
                if d["merged"] == true || conflicts > 0 {
                    notice = Some(merge_notice(true, conflicts as usize));
                }
            }
            self.document = Some(d);
        } else if body.trim().is_empty() {
            self.document = None;
        }
        self.dirty = self.last_text != self.file.saved_text;
        self.file.dirty_since = self.dirty.then(Instant::now);
        // A save ends an undo step, unless a syllable is still being composed.
        let marked: bool = msg_send![&self.text, hasMarkedText];
        if !marked {
            self.text.breakUndoCoalescing();
        }
        match notice {
            Some(notice) => self.file_notice(notice),
            None if !self.dirty => self.writing_status("이 Mac에 저장됨"),
            None => {}
        }
        self.update_header();
        if refresh_drafts || state_turned {
            self.refresh_right();
        }
        true
    }

    /// Bring the editor in line with what the file now holds. Lines changed
    /// only outside come in and lines changed only here stay; where both
    /// changed the same line, what was written here stays. Returns how many
    /// such places there were.
    unsafe fn absorb(&mut self, disk: String) -> usize {
        let current = self.text.string().to_string();
        let merged = if current == self.file.saved_text {
            Merged { text: disk.clone(), conflicts: 0 }
        } else {
            merge3(&self.file.saved_text, &current, &disk)
        };
        if merged.text != current {
            editor::replace_document(&self.text, &merged.text);
        }
        self.last_text = self.text.string().to_string();
        self.file.saved_text = disk;
        self.dirty = self.last_text != self.file.saved_text;
        self.file.dirty_since = self.dirty.then(Instant::now);
        if self.dirty {
            self.edited_at = Instant::now();
        }
        merged.conflicts
    }

    /// Look at the open note's file about once a second, and at once when the
    /// window becomes key again, and take in what another program changed.
    pub unsafe fn follow_file(&mut self) {
        let key = self._window.isKeyWindow();
        let returned = key && !std::mem::replace(&mut self.file.was_key, key);
        if !returned && self.file.checked_at.elapsed() < FILE_CHECK {
            return;
        }
        self.file.checked_at = Instant::now();
        if self.snapshot || self.map.is_some() || self.preview.is_some() || self.diagram.is_some() || self.file.job.is_some() {
            return;
        }
        let Some(doc) = self.document.as_ref().filter(|d| d["kind"] == "md") else {
            return;
        };
        // The text is not replaced under a composing input method or an open cell.
        let marked: bool = msg_send![&self.text, hasMarkedText];
        if marked || editor::table_cell_is_editing(&self.text) {
            return;
        }
        let stamp = doc["absolute_path"].as_str().and_then(file_stamp);
        if stamp == self.file.stamp && !self.file.recheck && (stamp.is_some() || self.file.missing) {
            return;
        }
        self.file.recheck = false;
        match rpc(json!({"op":"note.read","id":doc["id"]})) {
            Ok(read) => self.take_in(read),
            Err(_) if stamp.is_none() => {
                self.file.missing = true;
                self.file.stamp = None;
                self.file_notice(("노트 파일이 없어졌습니다 · 내용은 화면에 남아 있고, 이어서 쓰면 원래 자리에 다시 저장합니다".to_owned(), NOTICE));
                self.refresh_right();
            }
            Err(e) => {
                // Wait for the file to change again before another try.
                self.file.stamp = stamp;
                self.set_status(&format!("바뀐 노트 파일을 읽지 못했습니다 · {e}"));
            }
        }
    }

    /// `read` is the open note as its file holds it now: follow a new name or
    /// place and take in changed text.
    pub unsafe fn take_in(&mut self, read: Value) {
        let Some(doc) = &self.document else {
            return;
        };
        let (moved, state_turned) = (read["path"] != doc["path"], read["analysis_state"] != doc["analysis_state"]);
        self.file.missing = false;
        self.file.stamp = read["absolute_path"].as_str().and_then(file_stamp);
        let disk = strv(&read, "body");
        self.document = Some(read);
        let mut notice = None;
        if disk != self.file.saved_text {
            let unsaved = self.dirty;
            let conflicts = self.absorb(disk);
            notice = Some(merge_notice(unsaved, conflicts));
        }
        if moved {
            // Images resolve from the note's new folder.
            editor::style_with_base(&self.text, self.document.as_ref().and_then(document_base));
            // Lines kept over an outside change matter more than the move.
            if !notice.as_ref().is_some_and(|(_, seconds)| *seconds > NOTICE) {
                notice = Some(("노트 파일의 이름이나 위치가 바뀌어 그 파일을 따라갑니다".to_owned(), NOTICE));
            }
        }
        if let Some(notice) = notice {
            self.file_notice(notice);
            self.update_header();
        }
        if moved || state_turned {
            self.refresh_right();
            self.sync_tree_selection();
        }
    }

    /// `flush` for an action that leaves the note. When the note cannot be
    /// saved its text can be kept as a draft, and the action goes on.
    pub unsafe fn leave_note(&mut self) -> bool {
        let left = self.flush() || (self.file.failed() && self.rescue_unsaved() && self.flush());
        if left {
            // Photos from the phone belong to the note they were asked for.
            crate::phone_link::note_left();
        }
        left
    }

    /// The note could not be saved and the user is leaving it. Offer to keep
    /// what the editor holds as a separate draft, so nothing written is lost
    /// and the way out is not blocked. True when the text is safe.
    pub unsafe fn rescue_unsaved(&mut self) -> bool {
        let Some(ws) = self.workspace.clone() else {
            return false;
        };
        if !self.dirty || self.editing_suggestion().is_some() || self.last_text.trim().is_empty() {
            return false;
        }
        let title = self
            .document
            .as_ref()
            .map(|d| strv(d, "title"))
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| self.blank_title.clone());
        let kept = format!("{title} (보관)");
        let reason = if self.file.error.is_empty() { "저장 위치와 디스크 상태를 확인해 주세요." } else { &self.file.error };
        let message = format!(
            "{reason}\n\n지금 편집기에 있는 내용을 ‘{kept}’ 초안으로 따로 보관하고 계속할 수 있습니다. 원래 파일은 건드리지 않습니다."
        );
        if !confirm_action("현재 노트를 저장하지 못했습니다", &message, "초안으로 보관하고 계속") {
            return false;
        }
        match rpc(json!({"op":"draft.create","workspace_id":ws,"body":self.last_text})) {
            Ok(draft) => {
                // The body is what matters; the draft keeps its default title if this fails.
                let _ = rpc(json!({"op":"draft.rename","id":draft["id"],"title":kept,"expected_version":draft["version"]}));
                self.dirty = false;
                self.file.dirty_since = None;
                self.refresh_right();
                true
            }
            Err(e) => {
                alert("초안으로 보관하지 못했습니다", &format!("{e}\n내용은 편집기에 남아 있습니다."));
                false
            }
        }
    }
}

/// What the status line says after the file's outside changes came in, and
/// for how many seconds.
fn merge_notice(unsaved: bool, conflicts: usize) -> (String, u64) {
    match (unsaved, conflicts) {
        (false, _) => ("다른 앱에서 바뀐 내용을 다시 읽었습니다".to_owned(), NOTICE),
        (true, 0) => ("다른 앱에서 바뀐 내용과 여기서 쓴 내용을 합쳤습니다".to_owned(), NOTICE),
        (true, n) => (format!("다른 앱에서 바뀐 내용과 합쳤습니다 · 같은 줄 {n}곳은 여기서 쓴 내용을 남겼습니다"), 20),
    }
}
