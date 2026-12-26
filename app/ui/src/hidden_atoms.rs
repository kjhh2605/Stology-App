//! Hidden Markdown as units.
//!
//! The note keeps its Markdown source in the text view and never shows the
//! syntax. Each hidden run is declared here as an atom, and two gates keep
//! atoms whole whatever key, pointer or command asks for the change:
//! `rest` and `select` decide where a caret or a selection end may stand,
//! `guard` decides what an edit may remove.
//!
//! Offsets are UTF-8 bytes of the source the structure was built from.
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// `# `, `- `, `1. `, `> `, `- [ ] ` at the start of a line. The caret
    /// stands after it, never before or inside.
    Prefix,
    /// One of the two marks around inline text (`**`, `` ` ``, `[`, `](url)`,
    /// `<u>`). `span` is the text with both marks and `content` the text
    /// between them. A hidden run without a partner is its own span.
    Mark { span: Range<usize>, content: Range<usize> },
    /// Source drawn as one thing inside a line of text: a picture among
    /// words. It is crossed and deleted like a single character.
    Object,
    /// The opening or closing line of a code block; `block` is all of it.
    Fence { block: Range<usize>, opening: bool },
    /// Whole lines drawn as something else: an image with the blank line
    /// that separates it from what follows, or a rule.
    Drawn,
    /// A table drawn as a grid, with its blank line. Like `Drawn`; and in
    /// Markdown it is a table only under a blank line or under plain text.
    Table,
    /// The line break of a quote line with the blank line under it, which
    /// Markdown needs to end the quote and the note does not show. It is
    /// crossed and deleted as the one line break the reader sees.
    Gap,
    /// The end of a note that ends in a quote: the quote's line break and
    /// the blank line under it, if there is one. `row` is where the empty
    /// line under the quote starts, and that is where the writer types: the
    /// caret does not go below it, and what is written there gets the blank
    /// line that ends the quote.
    Tail { row: usize },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Atom {
    pub bytes: Range<usize>,
    pub kind: Kind,
}

/// What moved the caret, which decides the side of an atom it comes to rest on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// ← → and their selecting forms: one visible character at a time.
    Char,
    /// ↑ ↓ and page keys.
    Line,
    /// Word, line-end and document-end keys, and changes made by the editor.
    Jump,
    /// A click or a drag.
    Point,
}

#[derive(Debug, PartialEq)]
pub enum Guarded {
    /// The edit keeps every atom whole.
    Same,
    /// What to change instead, and where the caret goes afterwards.
    Edit { range: Range<usize>, replacement: String, caret: usize },
    /// Nothing would visibly change, or only hidden structure would break.
    Refuse,
}

/// The next composed-character boundary from a byte offset, forwards when the
/// flag is set. The editor asks AppKit; tests step by `char`.
pub type Step<'a> = &'a dyn Fn(usize, bool) -> usize;

#[derive(Debug, Default)]
pub struct Structure {
    atoms: Vec<Atom>,
    has_tables: bool,
}

fn is_line(kind: &Kind) -> bool {
    matches!(kind, Kind::Fence { .. } | Kind::Drawn | Kind::Table)
}

/// The end of the line above the line that starts at `start`.
fn before_break(source: &str, start: usize) -> usize {
    let head = &source[..start];
    let head = head.strip_suffix('\n').unwrap_or(head);
    head.strip_suffix('\r').unwrap_or(head).len()
}

fn line_start(source: &str, at: usize) -> usize {
    source[..at].rfind('\n').map_or(0, |n| n + 1)
}

/// Where the line holding `at` ends, after its line break.
fn line_end(source: &str, at: usize) -> usize {
    source[at..].find('\n').map_or(source.len(), |n| at + n + 1)
}

fn at_line_start(source: &str, at: usize) -> bool {
    at == 0 || source[..at].ends_with('\n')
}

impl Structure {
    /// Atoms may come in any order. A hidden line owns everything inside it,
    /// and of two atoms that overlap otherwise the first one stays.
    pub fn new(mut atoms: Vec<Atom>) -> Self {
        atoms.retain(|atom| atom.bytes.start < atom.bytes.end);
        atoms.sort_by_key(|atom| (atom.bytes.start, std::cmp::Reverse(atom.bytes.end), !is_line(&atom.kind)));
        let mut kept: Vec<Atom> = Vec::new();
        for atom in atoms {
            match kept.last() {
                Some(last) if atom.bytes.start < last.bytes.end => {
                    if is_line(&atom.kind) && !is_line(&last.kind) && atom.bytes.end >= last.bytes.end {
                        kept.pop();
                        kept.push(atom);
                    }
                }
                _ => kept.push(atom),
            }
        }
        let has_tables = kept.iter().any(|atom| atom.kind == Kind::Table);
        Self { atoms: kept, has_tables }
    }

    pub fn is_empty(&self) -> bool {
        self.atoms.is_empty()
    }

    #[cfg(test)]
    pub fn atoms(&self) -> &[Atom] {
        &self.atoms
    }

    /// The last atom that starts at or before `at`.
    fn index_at(&self, at: usize) -> Option<usize> {
        self.atoms.partition_point(|atom| atom.bytes.start <= at).checked_sub(1)
    }

    /// Marks that touch are crossed as one.
    fn cluster(&self, index: usize) -> Range<usize> {
        let mark = |i: usize| matches!(self.atoms[i].kind, Kind::Mark { .. });
        let (mut first, mut last) = (index, index);
        while first > 0 && mark(first - 1) && self.atoms[first - 1].bytes.end == self.atoms[first].bytes.start {
            first -= 1;
        }
        while last + 1 < self.atoms.len() && mark(last + 1) && self.atoms[last + 1].bytes.start == self.atoms[last].bytes.end {
            last += 1;
        }
        self.atoms[first].bytes.start..self.atoms[last].bytes.end
    }

    /// A closing fence right under its opening fence: the block has no line
    /// for its code yet, and the caret stands at the start of the closing one.
    fn opens_empty_block(&self, index: usize) -> bool {
        let Kind::Fence { opening: false, block } = &self.atoms[index].kind else {
            return false;
        };
        index > 0
            && self.atoms[index - 1].bytes.end == self.atoms[index].bytes.start
            && matches!(&self.atoms[index - 1].kind, Kind::Fence { opening: true, block: other } if other == block)
    }

    /// The atom that keeps a caret from standing at `at`.
    fn blocker(&self, at: usize) -> Option<usize> {
        let index = self.index_at(at)?;
        let Atom { bytes, kind } = &self.atoms[index];
        let blocked = match kind {
            Kind::Prefix => at < bytes.end,
            Kind::Mark { .. } => {
                let cluster = self.cluster(index);
                cluster.start < at && at < cluster.end
            }
            Kind::Object | Kind::Gap => bytes.start < at && at < bytes.end,
            Kind::Tail { row } => *row < at,
            Kind::Fence { .. } | Kind::Drawn | Kind::Table => {
                (bytes.start < at && at < bytes.end) || (at == bytes.start && !self.opens_empty_block(index))
            }
        };
        blocked.then_some(index)
    }

    pub fn rests(&self, at: usize) -> bool {
        self.blocker(at).is_none()
    }

    /// The quote's line break and the hidden blank line under it, when `at`
    /// is on that line.
    pub fn gap_at(&self, at: usize) -> Option<Range<usize>> {
        let atom = &self.atoms[self.blocker(at)?];
        (atom.kind == Kind::Gap).then(|| atom.bytes.clone())
    }

    /// The line breaks under a quote that `range` selects, when it selects
    /// nothing else.
    pub fn gap_holding(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let start = self.atoms.partition_point(|atom| atom.bytes.end < range.end);
        self.atoms[start..]
            .iter()
            .take_while(|atom| atom.bytes.start <= range.start)
            .find(|atom| atom.kind == Kind::Gap && atom.bytes.start <= range.start && range.end <= atom.bytes.end)
            .map(|atom| atom.bytes.clone())
    }

    /// The drawn block that ends where the caret stands at the start of the
    /// line below it.
    pub fn drawn_before(&self, at: usize) -> Option<Range<usize>> {
        let index = self.index_at(at.checked_sub(1)?)?;
        let atom = &self.atoms[index];
        (matches!(atom.kind, Kind::Drawn | Kind::Table) && atom.bytes.end == at).then(|| atom.bytes.clone())
    }

    /// The note ends with a hidden line, blank lines aside: there is no
    /// line of text below its last block.
    pub fn ends_hidden(&self, source: &str) -> bool {
        let written = source.trim_end().len();
        self.atoms.last().is_some_and(|atom| is_line(&atom.kind) && atom.bytes.end >= written)
    }

    /// The side of a run of marks a caret takes when no key carried it there.
    /// It stays with the character before it, like the caret of any rich
    /// text: at the end of marked text it is inside, before marked text it is
    /// outside, and at the start of a line it is inside what the line opens with.
    fn side(&self, source: &str, cluster: &Range<usize>) -> usize {
        let start = self.atoms.partition_point(|atom| atom.bytes.start < cluster.start);
        let closes = self.atoms[start..].iter()
            .take_while(|atom| atom.bytes.start < cluster.end)
            .any(|atom| {
                atom.bytes.end <= cluster.end
                    && matches!(&atom.kind, Kind::Mark { content, .. } if content.end <= atom.bytes.start)
            });
        if closes || self.visible_before(source, cluster.start) {
            cluster.start
        } else {
            cluster.end
        }
    }

    /// Something the reader sees stands on this line right before `at`.
    fn visible_before(&self, source: &str, at: usize) -> bool {
        if at_line_start(source, at) {
            return false;
        }
        !self.index_at(at.saturating_sub(1))
            .is_some_and(|i| self.atoms[i].bytes.end == at && self.atoms[i].kind == Kind::Prefix)
    }

    /// Where a caret that was at `from` and is asked to go to `to` comes to rest.
    pub fn rest(&self, source: &str, from: usize, to: usize, motion: Motion, step: Step) -> usize {
        let mut forward = to >= from;
        let mut at = to.min(source.len());
        for _ in 0..self.atoms.len() + 2 {
            let Some(index) = self.blocker(at) else {
                return at;
            };
            let Atom { bytes, kind } = &self.atoms[index];
            let (start, end) = (bytes.start, bytes.end);
            at = match kind {
                // ← from the start of the line's text goes to the line above.
                Kind::Prefix if motion == Motion::Char && !forward && from == end && start > 0 => before_break(source, start),
                Kind::Prefix => end,
                Kind::Mark { .. } => {
                    let cluster = self.cluster(index);
                    match motion {
                        // One key is one visible character. Marks have no
                        // width, so the caret crosses them together with the
                        // character behind them. At the end of a line there is
                        // none: the caret then stops outside the marks, which
                        // is how writing leaves bold text.
                        Motion::Char if forward => {
                            let next = source[cluster.end..].chars().next();
                            if from == cluster.start && next.is_some_and(|c| c != '\n' && c != '\r') {
                                step(cluster.end, true)
                            } else {
                                cluster.end
                            }
                        }
                        Motion::Char => {
                            if from == cluster.end && self.visible_before(source, cluster.start) {
                                step(cluster.start, false)
                            } else {
                                cluster.start
                            }
                        }
                        Motion::Jump if forward => cluster.end,
                        Motion::Jump => cluster.start,
                        Motion::Line | Motion::Point => self.side(source, &cluster),
                    }
                }
                Kind::Object => match motion {
                    Motion::Point | Motion::Line => {
                        if at - start < end - at {
                            start
                        } else {
                            end
                        }
                    }
                    _ if forward => end,
                    _ => start,
                },
                Kind::Gap => {
                    if forward || motion == Motion::Point {
                        end
                    } else {
                        start
                    }
                }
                Kind::Tail { row } => *row,
                Kind::Fence { .. } | Kind::Drawn | Kind::Table => {
                    if motion == Motion::Point {
                        // The foot of a code panel is the end of its code.
                        match kind {
                            Kind::Fence { opening: false, .. } if start > 0 => before_break(source, start),
                            _ => end,
                        }
                    } else if forward {
                        end
                    } else if start > 0 {
                        before_break(source, start)
                    } else {
                        // Nothing is above the first block of the note: the
                        // caret takes the first place below it.
                        forward = true;
                        end
                    }
                }
            };
        }
        at
    }

    /// Where the moving end of a selection comes to rest. Like a caret, but
    /// it may stand where a hidden line starts: the selection then holds
    /// that line whole, or nothing of it.
    fn reach(&self, source: &str, from: usize, to: usize, motion: Motion, step: Step) -> usize {
        if let Some(index) = self.blocker(to) {
            let Atom { bytes, kind } = &self.atoms[index];
            if is_line(kind) || matches!(kind, Kind::Tail { .. }) {
                return if to == bytes.start || to < from { bytes.start } else { bytes.end };
            }
        }
        self.rest(source, from, to, motion, step)
    }

    /// Nothing but marks lies between `start` and `end`.
    fn only_marks(&self, start: usize, end: usize) -> bool {
        start < end
            && self.index_at(start).is_some_and(|index| {
                let atom = &self.atoms[index];
                matches!(atom.kind, Kind::Mark { .. }) && start < atom.bytes.end && end <= self.cluster(index).end
            })
    }

    /// The selection `new` asked for after `old`, with no end inside an atom.
    /// The end that moved is carried like a caret; an end that jumped takes
    /// the whole atom it landed in. Marks alone show no selection: one that
    /// grew by a character goes on to the next one, and any other is the
    /// caret it began as.
    pub fn select(&self, source: &str, old: Range<usize>, new: Range<usize>, motion: Motion, step: Step) -> Range<usize> {
        if new.is_empty() {
            let from = if new.start <= old.start { old.start } else { old.end };
            let at = self.rest(source, from, new.start, motion, step);
            return at..at;
        }
        let moved_end = new.start == old.start && new.end != old.end;
        let moved_start = new.end == old.end && new.start != old.start;
        let (mut start, mut end) = (new.start, new.end);
        if moved_end && motion != Motion::Point {
            end = self.reach(source, old.end, new.end, motion, step);
            if self.only_marks(start, end) && motion == Motion::Char && new.end > old.end {
                end = self.reach(source, end, step(end, true), motion, step);
            }
            if self.only_marks(start, end) {
                end = start;
            }
        } else if moved_start && motion != Motion::Point {
            start = self.reach(source, old.start, new.start, motion, step);
            if self.only_marks(start, end) && motion == Motion::Char && new.start < old.start {
                start = self.reach(source, start, step(start, false), motion, step);
            }
            if self.only_marks(start, end) {
                start = end;
            }
        } else {
            if let Some(index) = self.blocker(start) {
                let Atom { bytes, kind } = &self.atoms[index];
                start = match kind {
                    // A selection that takes the line with its line break
                    // takes its prefix too; one inside the line leaves it.
                    Kind::Prefix if end >= line_end(source, bytes.start) && source[..line_end(source, bytes.start)].ends_with('\n') => bytes.start,
                    Kind::Prefix => bytes.end,
                    Kind::Mark { .. } => self.cluster(index).start,
                    Kind::Object | Kind::Gap | Kind::Fence { .. } | Kind::Drawn | Kind::Table => bytes.start,
                    Kind::Tail { row } => *row,
                };
            }
            if let Some(index) = self.blocker(end) {
                let Atom { bytes, kind } = &self.atoms[index];
                // Ending where a line starts selects nothing of that line.
                if end != bytes.start {
                    end = match kind {
                        Kind::Mark { .. } => self.cluster(index).end,
                        _ => bytes.end,
                    };
                }
            }
        }
        if start >= end {
            let at = self.rest(source, old.start, start.min(end), motion, step);
            return at..at;
        }
        start..end
    }

    /// The line prefix that holds `at`, its end excluded.
    fn prefix_holding(&self, at: usize) -> Option<&Range<usize>> {
        let atom = &self.atoms[self.index_at(at)?];
        (atom.kind == Kind::Prefix && at < atom.bytes.end).then_some(&atom.bytes)
    }

    /// An atom that only makes sense at the start of a line begins here.
    fn line_structure_at(&self, at: usize) -> Option<&Atom> {
        let atom = &self.atoms[self.index_at(at)?];
        (atom.bytes.start == at && (is_line(&atom.kind) || atom.kind == Kind::Prefix)).then_some(atom)
    }

    /// What an edit that replaces `range` with `text` has to become so that
    /// no atom is left in part. `caret` is where the caret stood when a key
    /// measured the range from it, and absent when a selection is replaced.
    ///
    /// The rules, in the order they apply:
    /// 1. Text typed where a hidden line starts gets a line of its own.
    /// 2. A delete key reaches what the caret could reach: forward over marks
    ///    to the next visible character, backward no further than the start
    ///    of the line's text or the block above. A drawn object goes whole.
    /// 3. A line's prefix goes with whole lines, or alone when a delete key
    ///    takes it from the start of the line's text. Never in part.
    /// 4. Marks, fences and drawn blocks leave only together with everything
    ///    they belong to. Otherwise they stay and the text around them goes.
    /// 5. Marks left around nothing are removed.
    /// 6. Text is never joined to the start of a hidden line. Joined to a
    ///    line with a prefix, that prefix is dropped.
    /// 7. A table keeps a blank line above it when an edit would put other
    ///    text there: under a list item or a quote it would stop being one.
    /// 8. Text written on the empty line under the quote that ends the note
    ///    gets a blank line above it: right under the quote it would be
    ///    read as more of the quote.
    pub fn guard(&self, source: &str, range: Range<usize>, text: &str, caret: Option<usize>, step: Step) -> Guarded {
        let whole_characters = source.is_char_boundary(range.start.min(source.len())) && source.is_char_boundary(range.end.min(source.len()));
        if self.atoms.is_empty() || range.end > source.len() || range.start > range.end || !whole_characters {
            return Guarded::Same;
        }
        let whole = self.whole(source, range.clone(), text, caret, step);
        let (asked, mut replacement) = match &whole {
            Guarded::Same => (range, text.to_owned()),
            Guarded::Edit { range, replacement, .. } => (range.clone(), replacement.clone()),
            Guarded::Refuse => return whole,
        };
        if !self.keep_table_apart(source, &asked, &mut replacement) {
            return whole;
        }
        if source[asked.clone()] == replacement {
            return Guarded::Refuse;
        }
        let caret = match whole {
            Guarded::Edit { caret, .. } => caret,
            _ => asked.start + text.len(),
        };
        Guarded::Edit { range: asked, replacement, caret }
    }

    /// Rule 7. Returns whether a line break was added to the replacement.
    fn keep_table_apart(&self, source: &str, range: &Range<usize>, replacement: &mut String) -> bool {
        if !self.has_tables {
            return false;
        }
        let start = self.atoms.partition_point(|atom| atom.bytes.start < range.end);
        let Some(table) = self.atoms[start..].iter().find(|atom| atom.kind == Kind::Table && atom.bytes.start >= range.end) else {
            return false;
        };
        let gap = &source[range.end..table.bytes.start];
        if !matches!(gap, "" | "\n" | "\r\n") {
            return false;
        }
        // The line right above the table, from text that ends where it starts.
        let above = |text: &str| {
            let text = text.strip_suffix('\n').unwrap_or(text);
            let text = text.strip_suffix('\r').unwrap_or(text);
            text.rsplit('\n').next().unwrap_or("").trim().to_owned()
        };
        // The line the edit starts in and the one before it are enough.
        let from = line_start(source, line_start(source, range.start).saturating_sub(1));
        let after = format!("{}{replacement}{gap}", &source[from..range.start]);
        let was = above(&source[..table.bytes.start]);
        // Text that stood there all along was no hindrance, and typing
        // within its line does not make it one. Nor is plain text.
        let same_line = !was.is_empty() && !source[range.clone()].contains('\n') && !replacement.contains('\n');
        let plain = !replacement.contains('\n') && self.plain_text_above(source, range.start);
        if above(&after).is_empty() || same_line || plain {
            return false;
        }
        let breaks = if source.contains("\r\n") { "\r\n" } else { "\n" };
        if !after.ends_with('\n') {
            replacement.push_str(breaks);
        }
        replacement.push_str(breaks);
        true
    }

    /// The lines from the one holding `at` up to the next blank line are
    /// plain text: none is a list item or a quote, or continues one. Under
    /// those, Markdown reads a table as more of their text.
    fn plain_text_above(&self, source: &str, at: usize) -> bool {
        let mut start = line_start(source, at);
        loop {
            let atom = self.index_at(start).map(|index| &self.atoms[index]).filter(|atom| atom.bytes.start == start);
            if atom.is_some_and(|atom| is_line(&atom.kind)) {
                return true;
            }
            if atom.is_some_and(|atom| atom.kind == Kind::Prefix) || source[start..].starts_with([' ', '\t']) {
                return false;
            }
            if start == 0 {
                return true;
            }
            let above = line_start(source, start - 1);
            if source[above..start].trim().is_empty() {
                return true;
            }
            start = above;
        }
    }

    /// Rules 1 to 6.
    fn whole(&self, source: &str, range: Range<usize>, text: &str, caret: Option<usize>, step: Step) -> Guarded {
        let (mut a, mut b) = (range.start, range.end);
        if a == b {
            return self.insertion(source, a, text, step);
        }
        if let Some(caret) = caret.filter(|_| text.is_empty()) {
            if caret == a {
                if let Some(index) = self.index_at(a) {
                    let bytes = &self.atoms[index].bytes;
                    match &self.atoms[index].kind {
                        Kind::Mark { .. } => {
                            let cluster = self.cluster(index);
                            if cluster.start == a && b <= cluster.end {
                                if cluster.end >= source.len() {
                                    return Guarded::Refuse;
                                }
                                (a, b) = (cluster.end, step(cluster.end, true));
                            }
                        }
                        Kind::Object | Kind::Gap if bytes.start == a && b <= bytes.end => b = bytes.end,
                        _ => {}
                    }
                }
            } else if caret == b {
                if let Some(index) = self.index_at(b - 1) {
                    let bytes = &self.atoms[index].bytes;
                    match &self.atoms[index].kind {
                        Kind::Mark { .. } => {
                            let cluster = self.cluster(index);
                            if cluster.end == b && cluster.start <= a {
                                if !self.visible_before(source, cluster.start) {
                                    return Guarded::Refuse;
                                }
                                (a, b) = (step(cluster.start, false), cluster.start);
                            }
                        }
                        Kind::Object | Kind::Gap if bytes.end == b && bytes.start <= a => a = bytes.start,
                        _ => {}
                    }
                }
                let start = line_start(source, b);
                let p_idx = self.atoms.partition_point(|atom| atom.bytes.start < start);
                if let Some(prefix) = self.atoms.get(p_idx).filter(|atom| atom.kind == Kind::Prefix && atom.bytes.start == start) {
                    // At the start of the line's text the prefix alone goes,
                    // as Backspace does there; further in, only that text.
                    let floor = if b > prefix.bytes.end { prefix.bytes.end } else { prefix.bytes.start };
                    a = a.max(floor.min(b));
                }
                let end_idx = self.atoms.partition_point(|atom| atom.bytes.end <= b);
                if let Some(above) = self.atoms[..end_idx].iter().rev().find(|atom| is_line(&atom.kind) && atom.bytes.end <= b) {
                    a = a.max(above.bytes.end.min(b));
                }
            }
        }
        // An end inside an atom lets go of it: what the range cuts stays.
        let cut = |at: usize| {
            self.index_at(at)
                .map(|index| &self.atoms[index])
                .filter(|atom| !matches!(atom.kind, Kind::Prefix | Kind::Tail { .. }) && atom.bytes.start < at && at < atom.bytes.end)
                .map(|atom| atom.bytes.clone())
        };
        if let Some(atom) = cut(a) {
            a = atom.end;
        }
        if let Some(atom) = cut(b) {
            b = atom.start;
        }
        if a >= b {
            return match self.insertion(source, a, text, step) {
                _ if text.is_empty() => Guarded::Refuse,
                Guarded::Same => Guarded::Edit { range: a..a, replacement: text.to_owned(), caret: a + text.len() },
                other => other,
            };
        }
        if let Some(prefix) = self.prefix_holding(a).cloned() {
            let whole_lines = b >= line_end(source, prefix.start) && (b == source.len() || at_line_start(source, b));
            // Alone it is what Backspace takes at the start of the line's text.
            let alone = b == prefix.end && text.is_empty();
            if a != prefix.start || !(whole_lines || alone) {
                a = prefix.end;
                b = b.max(a);
            }
        }
        if let Some(prefix) = self.prefix_holding(b).cloned() {
            if b > prefix.start {
                b = prefix.end;
            }
        }
        // Rule 5 first: marks whose text goes entirely go with it, unless new
        // text takes its place between them. That may empty the marks around.
        let inside = |whole: &Range<usize>, a: usize, b: usize| a <= whole.start && whole.end <= b;
        while let Some(span) = {
            let lo = self.atoms.partition_point(|atom| atom.bytes.end < a);
            self.atoms[lo..]
                .iter()
                .take_while(|atom| atom.bytes.start <= b)
                .find_map(|atom| match &atom.kind {
                    Kind::Mark { span, content }
                        if !content.is_empty()
                            && inside(content, a, b)
                            && !inside(span, a, b)
                            && (text.is_empty() || a != content.start) =>
                    {
                        Some(span.clone())
                    }
                    _ => None,
                })
        } {
            (a, b) = (a.min(span.start), b.max(span.end));
        }
        // Rule 4.
        let mut kept: Vec<(Range<usize>, bool)> = Vec::new();
        let lo = self.atoms.partition_point(|atom| atom.bytes.end <= a);
        for atom in self.atoms[lo..].iter().take_while(|atom| atom.bytes.start < b) {
            let stays = match &atom.kind {
                Kind::Prefix | Kind::Tail { .. } => false,
                Kind::Mark { span, .. } => !inside(span, a, b),
                Kind::Fence { block, .. } => !inside(block, a, b),
                Kind::Object | Kind::Gap | Kind::Drawn | Kind::Table => !inside(&atom.bytes, a, b),
            };
            if stays {
                kept.push((atom.bytes.start.max(a)..atom.bytes.end.min(b), is_line(&atom.kind)));
            }
        }
        let mut replacement = text.to_owned();
        for (piece, line) in &kept {
            let starts_line = if replacement.is_empty() { at_line_start(source, a) } else { replacement.ends_with('\n') };
            if *line && !starts_line && at_line_start(source, piece.start) {
                // Keep the original line ending when restoring a protected
                // fence after a selection replacement.
                let crlf = source[..piece.start].ends_with("\r\n")
                    || (piece.start == 0 && source[piece.clone()].ends_with("\r\n"));
                replacement.push_str(if crlf { "\r\n" } else { "\n" });
            }
            replacement.push_str(&source[piece.clone()]);
        }
        // Rule 6.
        if b > a && source[..b].ends_with('\n') {
            if let Some(next) = self.line_structure_at(b) {
                let starts_line = if replacement.is_empty() { at_line_start(source, a) } else { replacement.ends_with('\n') };
                if !starts_line {
                    if next.kind == Kind::Prefix && text.is_empty() {
                        b = next.bytes.end;
                    } else {
                        b = before_break(source, b).max(a);
                    }
                }
            }
        }
        // Shortened so, the range may end between the two line breaks under
        // a quote: it lets go of both.
        if let Some(gap) = self.index_at(b).map(|index| &self.atoms[index]).filter(|atom| atom.kind == Kind::Gap && atom.bytes.start < b && b < atom.bytes.end) {
            b = gap.bytes.start.max(a);
        }
        if a == range.start && b == range.end && replacement == text {
            Guarded::Same
        } else if source[a..b] == replacement {
            Guarded::Refuse
        } else {
            Guarded::Edit { range: a..b, caret: a + text.len(), replacement }
        }
    }

    fn insertion(&self, source: &str, at: usize, text: &str, step: Step) -> Guarded {
        let breaks = if source.contains("\r\n") { "\r\n" } else { "\n" };
        let own_line = |at: usize| Guarded::Edit {
            range: at..at,
            replacement: if text.ends_with('\n') { text.to_owned() } else { format!("{text}{breaks}") },
            caret: at + text.len(),
        };
        let hidden_line_at = |at: usize| self.index_at(at).is_some_and(|i| self.atoms[i].bytes.start == at && is_line(&self.atoms[i].kind));
        // Rule 8. Below the blank line that ends the note the text stays
        // where the caret was put, a row lower.
        let tail = self.atoms.last().filter(|atom| matches!(atom.kind, Kind::Tail { row } if at == row || at == atom.bytes.end));
        if let Some(tail) = tail.filter(|_| !text.is_empty()) {
            // Enter on that blank line is one more row: the line stays the
            // one that ends the quote, and the caret stands below it.
            let end = tail.bytes.end;
            if at < end && matches!(text, "\n" | "\r\n") {
                return Guarded::Edit { range: end..end, replacement: text.to_owned(), caret: end + text.len() };
            }
            return Guarded::Edit { range: at..at, replacement: format!("{breaks}{text}"), caret: at + breaks.len() + text.len() };
        }
        match self.blocker(at) {
            Some(_) if hidden_line_at(at) => own_line(at),
            Some(_) => {
                let to = self.rest(source, at, at, Motion::Point, step);
                match self.insertion(source, to, text, step) {
                    Guarded::Same => Guarded::Edit { range: to..to, replacement: text.to_owned(), caret: to + text.len() },
                    other => other,
                }
            }
            None if hidden_line_at(at) => own_line(at),
            // Below a hidden last line that has no line break of its own.
            None if at == source.len()
                && !source.ends_with('\n')
                && self.atoms.last().is_some_and(|atom| atom.bytes.end == at && is_line(&atom.kind)) =>
            {
                Guarded::Edit { range: at..at, replacement: format!("{breaks}{text}"), caret: at + breaks.len() + text.len() }
            }
            None => Guarded::Same,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by_char(source: &str) -> impl Fn(usize, bool) -> usize + '_ {
        move |at, forward| {
            if forward {
                at + source[at..].chars().next().map_or(0, char::len_utf8)
            } else {
                source[..at].char_indices().next_back().map_or(0, |(i, _)| i)
            }
        }
    }

    /// Both marks of `open` … `close` around the first `text` in `source`.
    fn pair(source: &str, open: &str, text: &str, close: &str) -> [Atom; 2] {
        let start = source.find(&format!("{open}{text}{close}")).unwrap();
        let content = start + open.len()..start + open.len() + text.len();
        let span = start..content.end + close.len();
        let kind = Kind::Mark { span: span.clone(), content: content.clone() };
        [Atom { bytes: span.start..content.start, kind: kind.clone() }, Atom { bytes: content.end..span.end, kind }]
    }

    fn prefix(source: &str, text: &str) -> Atom {
        let start = source.find(text).unwrap();
        Atom { bytes: start..start + text.len(), kind: Kind::Prefix }
    }

    fn apply(source: &str, structure: &Structure, range: Range<usize>, text: &str, caret: Option<usize>) -> (String, Option<usize>) {
        let mut result = source.to_owned();
        match structure.guard(source, range.clone(), text, caret, &by_char(source)) {
            Guarded::Same => {
                result.replace_range(range.clone(), text);
                (result, Some(range.start + text.len()))
            }
            Guarded::Edit { range, replacement, caret } => {
                result.replace_range(range, &replacement);
                (result, Some(caret))
            }
            Guarded::Refuse => (result, None),
        }
    }

    #[test]
    fn arrows_cross_marks_with_the_character_behind_them() {
        let source = "가**나다**라";
        let s = Structure::new(pair(source, "**", "나다", "**").into());
        let step = by_char(source);
        let (가, open, 나, 다, close, 라) = (3, 5, 8, 11, 13, 16);
        // → from before the marks lands after the first bold character.
        assert_eq!(s.rest(source, 가, 가 + 1, Motion::Char, &step), 나);
        // → from the end of the bold text lands after the next character.
        assert_eq!(s.rest(source, 다, 다 + 1, Motion::Char, &step), 라);
        // ← mirrors both.
        assert_eq!(s.rest(source, close, close - 1, Motion::Char, &step), 나);
        assert_eq!(s.rest(source, open, open - 1, Motion::Char, &step), 0);
        // No position inside a mark survives any motion.
        for motion in [Motion::Char, Motion::Line, Motion::Jump, Motion::Point] {
            for to in [가 + 1, 다 + 1] {
                for from in [0, source.len()] {
                    let at = s.rest(source, from, to, motion, &step);
                    assert!(s.rests(at), "{motion:?} {from}->{to} rests at {at}");
                }
            }
        }
    }

    #[test]
    fn the_caret_leaves_marked_text_at_the_end_of_a_line() {
        let source = "**굵게**\n다음";
        let s = Structure::new(pair(source, "**", "굵게", "**").into());
        let step = by_char(source);
        let (inside, outside) = (8, 10);
        // C-3: → at the end of bold text stops outside the closing marks.
        assert_eq!(s.rest(source, inside, inside + 1, Motion::Char, &step), outside);
        // ← from there moves one character, as every ← does.
        assert_eq!(s.rest(source, outside, outside - 1, Motion::Char, &step), 5);
        // At the start of the line ← stops outside the opening marks.
        assert_eq!(s.rest(source, 2, 1, Motion::Char, &step), 0);
        assert_eq!(s.rest(source, 0, 1, Motion::Char, &step), 2 + "굵".len());
        // A click at the end of the line continues the bold text; a click
        // at the start of the line is inside it too.
        assert_eq!(s.rest(source, 0, outside - 1, Motion::Point, &step), inside);
        assert_eq!(s.rest(source, 5, 1, Motion::Point, &step), 2);
    }

    #[test]
    fn a_line_prefix_is_never_entered() {
        let source = "가\n- 나";
        let s = Structure::new(vec![prefix(source, "- ")]);
        let step = by_char(source);
        let (above, text) = (3, 6);
        assert_eq!(s.rest(source, above, above + 1, Motion::Char, &step), text);
        assert_eq!(s.rest(source, text, text - 1, Motion::Char, &step), above);
        assert_eq!(s.rest(source, 9, 4, Motion::Jump, &step), text);
        assert_eq!(s.rest(source, 0, 5, Motion::Point, &step), text);
        // ⇧← from the start of the text selects the line break above, not half a prefix.
        assert_eq!(s.select(source, text..9, 5..9, Motion::Char, &step), above..9);
        // A drag from inside the line above to inside this one keeps the prefix out
        // only when it could not take the whole line.
        assert_eq!(s.select(source, 0..0, 5..9, Motion::Point, &step), text..9);
    }

    #[test]
    fn hidden_lines_are_stepped_over() {
        let source = "가\n```\n코드\n```\n나";
        let (open, close) = (4..8, 15..19);
        let block = open.start..close.end;
        let s = Structure::new(vec![
            Atom { bytes: open.clone(), kind: Kind::Fence { block: block.clone(), opening: true } },
            Atom { bytes: close.clone(), kind: Kind::Fence { block, opening: false } },
        ]);
        let step = by_char(source);
        assert_eq!(s.rest(source, 3, 4, Motion::Char, &step), open.end);
        assert_eq!(s.rest(source, open.end, open.end - 1, Motion::Char, &step), 3);
        assert_eq!(s.rest(source, 14, 15, Motion::Char, &step), close.end);
        assert_eq!(s.rest(source, close.end, close.end - 1, Motion::Char, &step), 14);
        // A click on the foot of the panel is the end of the code.
        assert_eq!(s.rest(source, 0, 16, Motion::Point, &step), 14);
    }

    #[test]
    fn deleting_keeps_marks_whole_and_drops_empty_ones() {
        let source = "가**나다**라";
        let s = Structure::new(pair(source, "**", "나다", "**").into());
        // A selection from before the bold text into it keeps both marks.
        assert_eq!(apply(source, &s, 0..8, "", None).0, "**다**라");
        // Out of it likewise.
        assert_eq!(apply(source, &s, 8..16, "", None).0, "가**나**");
        // Taking everything between the marks takes the marks.
        assert_eq!(apply(source, &s, 5..11, "", None).0, "가라");
        // Typing over everything between them keeps the text bold.
        assert_eq!(apply(source, &s, 5..11, "새", None).0, "가**새**라");
        // The whole span goes as asked.
        assert_eq!(s.guard(source, 3..13, "", None, &by_char(source)), Guarded::Same);
        // fn+Delete before the marks deletes the first bold character.
        assert_eq!(apply(source, &s, 3..4, "", Some(3)).0, "가**다**라");
        // Backspace after the marks deletes the last one.
        assert_eq!(apply(source, &s, 12..13, "", Some(13)).0, "가**나**라");
    }

    #[test]
    fn deleting_never_leaves_half_a_prefix_or_joins_onto_one() {
        let source = "가\n- 나\n- 다";
        let s = Structure::new(vec![
            Atom { bytes: 4..6, kind: Kind::Prefix },
            Atom { bytes: 10..12, kind: Kind::Prefix },
        ]);
        // fn+Delete at the end of the line above joins the text, without the prefix.
        assert_eq!(apply(source, &s, 3..4, "", Some(3)).0, "가나\n- 다");
        // ⌥⌫ from inside an item stops at the start of its text.
        assert_eq!(apply(source, &s, 4..9, "", Some(9)).0, "가\n- \n- 다");
        // A selection inside two items joins them as one item.
        assert_eq!(apply(source, &s, 6..12, "", None).0, "가\n- 다");
        // Whole lines go with their prefixes.
        assert_eq!(s.guard(source, 4..10, "", None, &by_char(source)), Guarded::Same);
        // From the start of an item into the middle of another, the first stays an item.
        assert_eq!(apply("- 가\n- 나다", &Structure::new(vec![
            Atom { bytes: 0..2, kind: Kind::Prefix },
            Atom { bytes: 6..8, kind: Kind::Prefix },
        ]), 0..11, "", None).0, "- 다");
    }

    #[test]
    fn hidden_lines_are_never_joined_or_cut() {
        let source = "가\n```\n코드\n```\n나";
        let (open, close) = (4..8, 15..19);
        let block = open.start..close.end;
        let s = Structure::new(vec![
            Atom { bytes: open.clone(), kind: Kind::Fence { block: block.clone(), opening: true } },
            Atom { bytes: close.clone(), kind: Kind::Fence { block, opening: false } },
        ]);
        // fn+Delete at the end of the line above the block changes nothing.
        assert_eq!(apply(source, &s, 3..4, "", Some(3)), (source.to_owned(), None));
        // Nor does Backspace on the line below it.
        assert_eq!(apply(source, &s, 18..19, "", Some(19)), (source.to_owned(), None));
        // A selection from the code to the text below keeps the closing fence.
        assert_eq!(apply(source, &s, 11..22, "", None).0, "가\n```\n코\n```\n");
        // One from the text above into the code keeps the opening fence.
        assert_eq!(apply(source, &s, 0..11, "", None).0, "```\n드\n```\n나");
        // The block goes when all of it is selected.
        assert_eq!(apply(source, &s, 4..19, "", None).0, "가\n나");
        // Text typed over the line break above the block stays on its own line.
        assert_eq!(apply(source, &s, 3..4, "x", None).0, "가x\n```\n코드\n```\n나");
    }

    #[test]
    fn typing_at_a_hidden_line_gets_its_own_line() {
        let source = "```\n```";
        let block = 0..7;
        let s = Structure::new(vec![
            Atom { bytes: 0..4, kind: Kind::Fence { block: block.clone(), opening: true } },
            Atom { bytes: 4..7, kind: Kind::Fence { block, opening: false } },
        ]);
        let step = by_char(source);
        // A block without a line for its code: the caret stands on the closing fence.
        assert!(s.rests(4));
        assert_eq!(apply(source, &s, 4..4, "x", None), ("```\nx\n```".to_owned(), Some(5)));
        // After a last hidden line the text starts a new line.
        assert_eq!(apply(source, &s, 7..7, "x", None), ("```\n```\nx".to_owned(), Some(9)));
        // Before the first one too.
        assert_eq!(apply(source, &s, 0..0, "x", None), ("x\n```\n```".to_owned(), Some(1)));
        // ⌘↑ in a note that starts with a block takes the first place in or below it.
        assert_eq!(s.rest(source, 7, 0, Motion::Jump, &step), 4);
    }

    #[test]
    fn an_object_is_one_character() {
        let source = "가![그림](a.png)나";
        let s = Structure::new(vec![Atom { bytes: 3..19, kind: Kind::Object }]);
        let step = by_char(source);
        assert_eq!(s.rest(source, 3, 4, Motion::Char, &step), 19);
        assert_eq!(s.rest(source, 19, 18, Motion::Char, &step), 3);
        assert_eq!(apply(source, &s, 18..19, "", Some(19)).0, "가나");
        assert_eq!(apply(source, &s, 3..5, "", Some(3)).0, "가나");
        assert_eq!(apply(source, &s, 0..8, "", None).0, "![그림](a.png)나");
    }

    #[test]
    fn the_blank_line_under_a_quote_is_one_line_break() {
        let source = "> q\n\n다음";
        let s = Structure::new(vec![prefix(source, "> "), Atom { bytes: 3..5, kind: Kind::Gap }]);
        let step = by_char(source);
        let (quote, hidden, below) = (3, 4, 5);
        assert!(s.rests(quote) && !s.rests(hidden) && s.rests(below) && s.gap_at(hidden) == Some(quote..below) && s.gap_at(below).is_none());
        // Every key goes from the end of the quote to the line below and back.
        for motion in [Motion::Char, Motion::Line, Motion::Jump] {
            assert_eq!(s.rest(source, quote, hidden, motion, &step), below, "{motion:?}");
            assert_eq!(s.rest(source, below, hidden, motion, &step), quote, "{motion:?}");
        }
        assert_eq!(s.rest(source, 0, hidden, Motion::Point, &step), below);
        // ⇧→ takes the line break whole.
        assert_eq!(s.select(source, quote..quote, quote..hidden, Motion::Char, &step), quote..below);
        // Backspace on the line below and fn+Delete at the end of the quote
        // join the two lines: both line breaks go.
        assert_eq!(apply(source, &s, hidden..below, "", Some(below)), ("> q다음".to_owned(), Some(quote)));
        assert_eq!(apply(source, &s, quote..hidden, "", Some(quote)), ("> q다음".to_owned(), Some(quote)));
        // A selection that ends between them leaves both.
        assert_eq!(apply(source, &s, 2..hidden, "", None).0, "> \n\n다음");
        assert_eq!(apply(source, &s, hidden..source.len(), "", None).0, "> q\n\n");
        // The quote goes with its blank line.
        assert_eq!(s.guard(source, 0..below, "", None, &step), Guarded::Same);
        // Writing at either side of it is writing in that line.
        assert_eq!(s.guard(source, quote..quote, "x", None, &step), Guarded::Same);
        assert_eq!(s.guard(source, below..below, "x", None, &step), Guarded::Same);

        // Above a hidden line there is nothing to join: the blank line stays.
        let source = "> q\n\n```\n코드\n```";
        let block = 5..source.len();
        let s = Structure::new(vec![
            prefix(source, "> "),
            Atom { bytes: 3..5, kind: Kind::Gap },
            Atom { bytes: 5..9, kind: Kind::Fence { block: block.clone(), opening: true } },
            Atom { bytes: 16..19, kind: Kind::Fence { block, opening: false } },
        ]);
        assert_eq!(apply(source, &s, 3..4, "", Some(3)), (source.to_owned(), None));
        assert_eq!(s.rest(source, 9, 8, Motion::Char, &by_char(source)), 3);
    }
}
