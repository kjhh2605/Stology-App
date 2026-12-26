// 노트 장면. 실제 앱의 문서 카드를 재현한 프레임에서 입력 → 선택 → 키 → 결과를 보여 준다.
// 키는 app/docs/keyboard-shortcuts.md와 앱 단축키 패널(shortcut_panel.rs)을 따른다.
import { sweepSelect, clearSelect, markRange, typeChars } from './runtime.js';
import { buildApp, makeLine, tableBlock, diagramBlock, buildDiagramEditor, buildBrowser, browserResults, readerPage, translatePill, slashMenu, formatBar, linkPopover, contextMenu, h } from './frames.js';
import { UI } from './ui-labels.js';
import { typeSpeed, spot, moveTo, clickOn, focusAt, typeLine, typeLines, colorCode } from './kit.js';

const noteApp = (ctx, blocks, opts = {}) => buildApp(ctx.root, {
  S: ctx.S, reduced: ctx.reduced, kind: ctx.kind || 'pane',
  panel: { mode: 'materials', selected: 'note' }, doc: { blocks }, ...opts,
});
/** 문서 흐름의 ref 줄 뒤에 새 블록을 넣는다 */
function insertAfter(app, ref, spec) {
  const b = spec.el ? spec : makeLine(spec);
  ref.el.after(b.el);
  return b;
}
/* ---------- 선택한 글자에 서식 ---------- */
function inlineFormat(ctx, keys, cls, f = cls, pick = 'word') {
  const { tl, S, lang } = ctx, N = S.scenes.note, F = S.scenes.fmt;
  const text = pick === 'formula' ? F.formulaLine : F.line, word = pick === 'formula' ? F.formula : F.word;
  const app = noteApp(ctx, [{ kind: 'h2', text: F.heading }, { kind: 'p', text: N.blocks[0].text }, { kind: 'p', text, typed: true }]);
  const L = app.doc.lines[2];
  focusAt(app, tl, 0, L.el, 60);
  let t = typeLine(tl, 400, L, typeSpeed(lang));
  const [a, b] = L.range(word);
  tl.at(t + 250, () => L.caretOff());
  t = sweepSelect(tl, t + 400, L.chars, a, b, 420);
  let bar;
  tl.at(t + 60, () => { const r = app.R(L.chars[a]); bar = formatBar(app.frame, r.x - 4, r.y - 38); bar.show(); });
  const press = t + 700;
  app.toast.key(tl, press, keys, 1100);
  tl.at(press + 40, () => { bar?.hot(f); markRange(L.chars, a, b, cls); });
  tl.at(press + 1000, () => { clearSelect(L.chars); bar?.hide(); });
  return { hold: 1700 };
}

function linkScene(ctx) {
  const { tl, S, lang } = ctx, N = S.scenes.note, F = S.scenes.fmt;
  const app = noteApp(ctx, [{ kind: 'h2', text: F.heading }, { kind: 'p', text: N.blocks[0].text }, { kind: 'p', text: F.linkLine, typed: true }]);
  const L = app.doc.lines[2];
  focusAt(app, tl, 0, L.el, 60);
  let t = typeLine(tl, 400, L, typeSpeed(lang));
  const [a, b] = L.range(F.linkWord);
  tl.at(t + 250, () => L.caretOff());
  t = sweepSelect(tl, t + 400, L.chars, a, b, 380);
  const press = t + 500;
  app.toast.key(tl, press, ['⌘', 'K'], 900);
  let pop, url = [];
  tl.at(press + 80, () => { const r = app.R(L.chars[a]); pop = linkPopover(app.frame, r.x - 4, r.y + r.h + 8); pop.show(); });
  const chars = [...F.url];
  chars.forEach((c, i) => tl.at(press + 500 + i * 45, () => { if (!url.length) { pop.ph.classList.add('off'); url = pop.type(F.url); } url[i]?.classList.add('on'); }));
  const enter = press + 500 + chars.length * 45 + 350;
  app.toast.key(tl, enter, ['Enter'], 800);
  tl.at(enter + 60, () => { pop?.hide(); clearSelect(L.chars); markRange(L.chars, a, b, 'a'); });
  return { hold: 1700 };
}

/* ---------- 문단 형식 ---------- */
function headings(ctx) {
  const { tl, S, lang } = ctx, N = S.scenes.note, F = S.scenes.fmt, sp = typeSpeed(lang);
  const app = noteApp(ctx, [{ kind: 'p', text: N.blocks[0].text }, { kind: 'p', text: F.heading, typed: true }]);
  const L = app.doc.lines[1];
  focusAt(app, tl, 0, app.doc.flow, 20);
  let t = typeLine(tl, 400, L, sp);
  const press = t + 450;
  app.toast.key(tl, press, ['⌘', '⌥', '2'], 1000);
  tl.at(press + 60, () => L.setKind('h2'));
  // Markdown으로: ## 다음 Space에서 제목으로 바뀐다
  const md = insertAfter(app, L, { kind: 'p', text: '### ' + N.blocks[1].text, typed: true });
  const marks = 4;
  tl.at(press + 1300, () => { L.caretOff(); md.caretOn(); });
  t = typeChars(tl, press + 1400, md.chars.slice(0, 3), 150);
  app.toast.key(tl, t + 80, ['Space'], 800);
  tl.at(t + 160, () => { md.chars.slice(0, marks).forEach(c => c.remove()); md.chars.splice(0, marks); md.setKind('h3'); });
  t = typeChars(tl, t + 420, md.chars, sp);
  tl.at(t + 300, () => md.caretOff());
  return { hold: 1700 };
}

function bullet(ctx) {
  const { tl, S, lang } = ctx, F = S.scenes.fmt, sp = Math.max(24, typeSpeed(lang) - 18);
  const app = noteApp(ctx, [{ kind: 'h2', text: F.heading }, ...F.bullets.map(text => ({ kind: 'p', text, typed: true }))]);
  const items = app.doc.lines.slice(1);
  focusAt(app, tl, 0, app.doc.flow, 20);
  let t = typeLines(tl, 400, items, sp);
  tl.at(t, () => items.at(-1).caretOff());
  items.forEach((l, i) => sweepSelect(tl, t + 300 + i * 150, l.chars, 0, l.chars.length, 200));
  t += 300 + items.length * 150 + 200;
  app.toast.key(tl, t, ['⌘', '⌥', '5'], 1000);
  tl.at(t + 60, () => items.forEach(l => l.setKind('ul')));
  tl.at(t + 900, () => items.forEach(l => clearSelect(l.chars)));
  // 첫 항목 끝에서 Enter → Tab으로 들여쓴 하위 항목
  const child = insertAfter(app, items[0], { kind: 'ul', text: F.child, typed: true });
  child.el.hidden = true;
  t += 1400;
  tl.at(t, () => items[0].caretOn());
  app.toast.key(tl, t + 300, ['Enter'], 600);
  tl.at(t + 360, () => { items[0].caretOff(); child.el.hidden = false; child.caretOn(); });
  app.toast.key(tl, t + 1000, ['Tab'], 700);
  tl.at(t + 1060, () => child.setKind('ul', { indent: 1 }));
  t = typeChars(tl, t + 1400, child.chars, sp);
  tl.at(t + 300, () => child.caretOff());
  return { hold: 1600 };
}

function numbered(ctx) {
  const { tl, S, lang } = ctx, F = S.scenes.fmt, sp = Math.max(24, typeSpeed(lang) - 14);
  const app = noteApp(ctx, [{ kind: 'h2', text: F.heading }, ...F.numbered.map(text => ({ kind: 'p', text: '1. ' + text, typed: true }))]);
  const items = app.doc.lines.slice(1);
  items.slice(1).forEach(l => { l.el.hidden = true; });
  focusAt(app, tl, 0, app.doc.flow, 20);
  // 첫 줄: 1. 다음 Space → 번호 목록. 이후 Enter마다 번호가 이어진다
  const first = items[0];
  tl.at(400, () => first.caretOn());
  let t = typeChars(tl, 500, first.chars.slice(0, 2), 160);
  app.toast.key(tl, t + 60, ['Space'], 700);
  tl.at(t + 140, () => { first.chars.slice(0, 3).forEach(c => c.remove()); first.chars.splice(0, 3); first.setKind('ol', { n: 1 }); });
  t = typeChars(tl, t + 380, first.chars, sp);
  items.slice(1).forEach((l, i) => {
    app.toast.key(tl, t + 300, ['Enter'], 600);
    tl.at(t + 360, () => { items[i].caretOff(); l.chars.slice(0, 3).forEach(c => c.remove()); l.chars.splice(0, 3); l.setKind('ol', { n: i + 2 }); l.el.hidden = false; l.caretOn(); });
    t = typeChars(tl, t + 600, l.chars, sp);
  });
  tl.at(t + 300, () => items.at(-1).caretOff());
  return { hold: 1700 };
}

function checklist(ctx) {
  const { tl, S, lang } = ctx, F = S.scenes.fmt, sp = Math.max(24, typeSpeed(lang) - 14);
  const app = noteApp(ctx, [{ kind: 'h2', text: F.heading }, ...F.checks.map(text => ({ kind: 'p', text, typed: true }))]);
  const items = app.doc.lines.slice(1);
  focusAt(app, tl, 0, app.doc.flow, 20);
  let t = typeLines(tl, 400, items, sp);
  tl.at(t, () => items.at(-1).caretOff());
  items.forEach((l, i) => sweepSelect(tl, t + 300 + i * 150, l.chars, 0, l.chars.length, 200));
  t += 300 + items.length * 150 + 200;
  app.toast.key(tl, t, ['⌘', '⌥', '4'], 1000);
  tl.at(t + 60, () => items.forEach(l => l.setKind('check')));
  tl.at(t + 900, () => items.forEach(l => clearSelect(l.chars)));
  t = clickOn(app, tl, t + 1100, () => items[0].pre.querySelector('.cb'), { dur: 600, onClick: () => items[0].check(true) });
  return { hold: 1700 };
}

function quote(ctx) {
  const { tl, S, lang } = ctx, N = S.scenes.note, F = S.scenes.fmt, sp = typeSpeed(lang);
  const app = noteApp(ctx, [{ kind: 'p', text: N.blocks[0].text }, { kind: 'p', text: '> ' + F.quote, typed: true }, { kind: 'p', text: F.afterQuote, typed: true }]);
  const [, q, after] = app.doc.lines;
  after.el.hidden = true;
  focusAt(app, tl, 0, app.doc.flow, 20);
  tl.at(400, () => q.caretOn());
  let t = typeChars(tl, 500, q.chars.slice(0, 1), 150);
  app.toast.key(tl, t + 60, ['Space'], 700);
  tl.at(t + 140, () => { q.chars.slice(0, 2).forEach(c => c.remove()); q.chars.splice(0, 2); q.setKind('quote'); });
  t = typeChars(tl, t + 400, q.chars, sp);
  app.toast.key(tl, t + 300, ['Enter'], 700);
  tl.at(t + 360, () => { q.caretOff(); after.el.hidden = false; after.caretOn(); });
  t = typeChars(tl, t + 700, after.chars, sp);
  tl.at(t + 300, () => after.caretOff());
  return { hold: 1700 };
}

function codeBlock(ctx) {
  const { tl, S } = ctx, F = S.scenes.fmt;
  const app = noteApp(ctx, [{ kind: 'h2', text: F.heading }, { kind: 'p', text: F.formulaLine }, { kind: 'p', text: '```' + F.codeLang, typed: true }]);
  const fence = app.doc.lines[2];
  focusAt(app, tl, 0, app.doc.flow, 20);
  const block = h('div', 'ln code', `<span class="pre"><span class="lang">${F.codeLang}</span></span>`);
  const rows = F.code.map(text => { const row = makeLine({ kind: 'p', text, typed: true }); row.el.className = 'code-row'; colorCode(row); block.appendChild(row.el); return row; });
  block.hidden = true;
  fence.el.after(block);
  let t = typeLine(tl, 400, fence, 95);
  app.toast.key(tl, t + 200, ['Enter'], 700);
  tl.at(t + 260, () => { fence.el.remove(); block.hidden = false; });
  t = typeLines(tl, t + 600, rows, 30, 220);
  tl.at(t, () => rows.at(-1).caretOff());
  return { hold: 1800 };
}

/** ⌘⇧A: 2×2 표. 마지막 칸에서 Tab을 누르면 행이 늘어난다 */
function table(ctx, { viaSlash = false } = {}) {
  const { tl, S, lang } = ctx, N = S.scenes.note, sp = typeSpeed(lang);
  const lines = N.blocks.slice(0, 5).map(b => ({ ...b }));
  const app = noteApp(ctx, [...lines, { kind: 'p', text: viaSlash ? '/' + N.slashFilter : '', typed: true }]);
  const L = app.doc.lines.at(-1);
  const tb = tableBlock(N.table, { typed: true });
  const extra = tb.el.querySelectorAll('tr')[2];
  extra.hidden = true;
  tb.el.hidden = true;
  L.el.after(tb.el);
  focusAt(app, tl, 0, L.el, 120);
  let t = 500;
  tl.at(t, () => L.caretOn());
  if (viaSlash) {
    // `/` → 메뉴, 글자를 치면 항목이 좁혀진다 → Enter
    let menu;
    t = 900;
    tl.at(t, () => { L.chars[0].classList.add('on'); const r = app.R(L.el); menu = slashMenu(app.frame, r.x + 4, r.y + r.h + 2); menu.show(); menu.hot(0); });
    const q = [...N.slashFilter];
    q.forEach((_, i) => tl.at(t + 700 + i * 170, () => { L.chars[i + 1].classList.add('on'); menu.filter(q.slice(0, i + 1).join('')); }));
    t += 700 + q.length * 170 + 600;
    app.toast.key(tl, t, ['Enter'], 800);
    tl.at(t + 60, () => { menu.hide(); L.el.hidden = true; tb.el.hidden = false; });
  } else {
    t = 800;
    app.toast.key(tl, t, ['⌘', '⇧', 'A'], 1000);
    tl.at(t + 60, () => { L.el.hidden = true; tb.el.hidden = false; });
  }
  // 칸을 차례로 채운다. 칸 사이는 Tab
  const caret = h('i', 'caret');
  const cells = tb.cells.flat();
  t += 500;
  cells.forEach((cell, i) => {
    if (i === 4) { app.toast.key(tl, t, ['Tab'], 600); tl.at(t + 60, () => { extra.hidden = false; }); t += 400; }
    else if (i) { app.toast.key(tl, t, ['Tab'], 450); t += 250; }
    tl.at(t, () => cell.td.appendChild(caret));
    t = typeChars(tl, t + 80, cell.chars, sp) + 260;
  });
  tl.at(t, () => caret.remove());
  return { hold: 1800 };
}

/** 좁은 화면에서는 입력 영역과 키 표시를 같은 화면 안에 둔다. */
function focusNoteDemo(app, width, height) {
  const { x, y, w } = app.R(app.center);
  const focusWidth = Math.min(w, width);
  app.cam.focus({ x, y, w: focusWidth, h: height });
  app.toast.el.style.setProperty('--demo-x', `${x + focusWidth / 2}px`);
  app.toast.el.style.setProperty('--demo-y', `${y + height - 52}px`);
}

/** 목록 입력 → Esc로 블록 선택 → ⌘⇧↑로 이동 → Enter로 글 끝에 복귀 */
function blocks(ctx) {
  const { tl, S, lang, reduced } = ctx, F = S.scenes.fmt;
  const app = noteApp(ctx, [
    { kind: 'h2', text: F.heading },
    ...F.moveLines.map(text => ({ kind: 'ul', text, typed: !reduced })),
  ], { extraClass: 'note-demo move-demo' });
  const items = app.doc.lines.slice(1), first = items[0], last = items.at(-1);
  const prev = items.at(-2), moveKeys = ['⌘', '⇧', '↑'];
  focusNoteDemo(app, 410, 300);
  if (reduced) {
    prev.el.before(last.el);
    last.block();
    app.toast.show(moveKeys);
    app.toast.el.classList.remove('pulse');
    return;
  }

  first.setKind('p');
  const dash = h('span', 'ch', '-');
  first.tx.prepend(dash);
  items.slice(1).forEach(l => { l.el.hidden = true; });
  tl.at(220, () => first.caretOn());
  tl.at(520, () => dash.classList.add('on'));
  app.toast.key(tl, 900, ['Space'], 600);
  tl.at(980, () => { dash.remove(); first.setKind('ul'); });
  let t = 1230;
  items.forEach((line, i) => {
    if (i) {
      app.toast.key(tl, t, ['Enter'], 550);
      tl.at(t + 70, () => { items[i - 1].caretOff(); line.el.hidden = false; line.caretOn(); });
      t += 250;
    }
    t = typeChars(tl, t, line.chars, lang === 'ko' ? 53 : 30) + 310;
  });
  app.toast.key(tl, t, ['Esc'], 850);
  tl.at(t + 70, () => { last.caretOff(); last.block(); });
  t += 1170;
  app.toast.key(tl, t, moveKeys, 1100);
  // 실제 줄 높이로 이동 거리를 정하고, 일시정지 때 줄도 같이 멈춘다.
  let from, to;
  tl.at(t + 80, () => {
    from = last.el.offsetTop;
    to = prev.el.offsetTop;
    prev.el.before(last.el);
    from -= last.el.offsetTop;
    to -= prev.el.offsetTop;
  });
  t = tl.during(t + 80, 440, p => {
    last.el.style.transform = p === 1 ? '' : `translateY(${from * (1 - p)}px)`;
    prev.el.style.transform = p === 1 ? '' : `translateY(${to * (1 - p)}px)`;
  });
  app.toast.key(tl, t + 940, ['Enter'], 760);
  tl.at(t + 1010, () => { last.block(false); last.caretOn(); });
  return { hold: 1450 };
}

/** ⌘D: 낱말 → 문장 → 블록 → 노트 전체 */
function expand(ctx) {
  const { tl, S } = ctx, F = S.scenes.fmt;
  const app = noteApp(ctx, [{ kind: 'h2', text: F.heading }, { kind: 'p', text: F.expand }, { kind: 'ul', text: F.bullets[0] }, { kind: 'ul', text: F.bullets[1] }]);
  const L = app.doc.lines[1], all = app.doc.lines;
  const [a, b] = L.range(F.expandWord);
  focusAt(app, tl, 0, app.doc.flow, 20);
  tl.at(500, () => L.caretAt(a + 1));
  app.toast.key(tl, 1300, ['⌘', 'D'], 700);
  tl.at(1360, () => { L.caretOff(); markRange(L.chars, a, b, 'sel'); });
  app.toast.key(tl, 2500, ['⌘', 'D'], 700);
  tl.at(2560, () => markRange(L.chars, 0, L.chars.length, 'sel'));
  app.toast.key(tl, 3700, ['⌘', 'D'], 700);
  tl.at(3760, () => { clearSelect(L.chars); L.block(true); });
  app.toast.key(tl, 4900, ['⌘', 'D'], 700);
  tl.at(4960, () => all.forEach(l => l.block(true)));
  return { hold: 1600 };
}

/** Markdown 입력: #, -, [], > 다음 Space */
function markdown(ctx) {
  const { tl, S, lang } = ctx, F = S.scenes.fmt, sp = Math.max(26, typeSpeed(lang) - 10);
  const specs = [['# ', F.heading, 'h1'], ['- ', F.bullets[0], 'ul'], ['[] ', F.checks[0], 'check'], ['> ', F.quote, 'quote']];
  const app = noteApp(ctx, specs.map(([mark, text]) => ({ kind: 'p', text: mark + text, typed: true })));
  const lines = app.doc.lines;
  lines.slice(1).forEach(l => { l.el.hidden = true; });
  focusAt(app, tl, 0, app.doc.flow, 20);
  let t = 400;
  specs.forEach(([mark, , kind], i) => {
    const l = lines[i], n = [...mark].length;
    tl.at(t, () => { lines[i - 1]?.caretOff(); l.el.hidden = false; l.caretOn(); });
    t = typeChars(tl, t + 100, l.chars.slice(0, n - 1), 150);
    app.toast.key(tl, t + 40, ['Space'], 600);
    tl.at(t + 120, () => { l.chars.slice(0, n).forEach(c => c.remove()); l.chars.splice(0, n); l.setKind(kind); });
    t = typeChars(tl, t + 320, l.chars, sp) + 300;
  });
  tl.at(t, () => lines.at(-1).caretOff());
  return { hold: 1600 };
}

/* ---------- 다이어그램(⌘⇧D) ---------- */
function diagram(ctx) {
  const { tl, S, lang, reduced } = ctx, N = S.scenes.note, D = N.diagram, L = UI.diagram;
  const app = noteApp(ctx, N.blocks.slice(0, 5), { extraClass: 'note-demo diagram-demo' });
  const doc = app.doc, last = doc.lines.at(-1);
  const insert = () => {
    app.show(doc.el);
    const block = diagramBlock(D, { width: 470 });
    last.el.after(block.el);
    doc.setFoot(L.saved);
    app.focus(block.el, 16);
  };
  if (reduced) { insert(); return; }

  focusNoteDemo(app, 560, 356);
  tl.at(260, () => last.caretOn());
  app.toast.key(tl, 790, ['⌘', '⇧', 'D'], 1000);
  const ed = buildDiagramEditor(S, { title: L.untitled, width: 444 });
  const { toolbar, fig } = ed;
  const palette = ed.el.querySelector('.dg-style');
  const arrows = [...fig.el.querySelectorAll('.ar')];
  const clear = () => fig.el.querySelectorAll('.sel, .pin').forEach(el => el.classList.remove('sel', 'pin'));
  tl.at(890, () => {
    last.caretOff();
    palette.hidden = true;
    toolbar.button('undo').classList.add('off');
    toolbar.button('trash').classList.add('off');
    app.show(ed.el);
  });

  // 한 번 선택한 도구로 하나를 그리면 선택 도구로 돌아온다.
  const finish = (box = null) => {
    toolbar.set('select');
    toolbar.button('undo').classList.remove('off');
    toolbar.button('trash').classList.remove('off');
    palette.hidden = false;
    palette.classList.toggle('arrow', !box);
    ed.mini.classList.add('on');
    box?.classList.add('sel');
  };
  let t = clickOn(app, tl, 1460, toolbar.button('rect'), {
    dur: 420, onClick: () => toolbar.set('rect'),
  });

  // 첫 상자는 Enter, 두 번째는 더블클릭으로 이름을 쓴다.
  function drawBox(box, label, method = 'fast') {
    const fast = method === 'fast', double = method === 'double';
    if (method !== 'first') {
      app.toast.key(tl, t, ['R'], fast ? 420 : 650);
      tl.at(t + 45, () => toolbar.set('rect'));
      t += 100;
    }
    t = moveTo(app, tl, t, box, { fx: 0, fy: 0, dur: fast ? 230 : 360 });
    tl.at(t + 60, () => { clear(); box.classList.add('on'); });
    t = app.pointer.drag(tl, t + 60, spot(app, box, 0, 0), spot(app, box, 1, 1), fast ? 200 : 480,
      p => { box.style.transform = p === 1 ? '' : `scale(${p})`; });
    tl.at(t + 20, () => finish(box));
    if (double) {
      t = moveTo(app, tl, t + 170, box, { dur: 230 });
      app.pointer.click(tl, t);
      app.pointer.click(tl, t + 170);
      t += 230;
    } else {
      t += fast ? 85 : 330;
      app.toast.key(tl, t, ['Enter'], fast ? 340 : 560);
    }
    app.pointer.hide(tl, t + 60);
    tl.at(t + 60, () => { box.classList.remove('sel'); box.classList.add('editing'); });
    const letters = [...label], speed = fast ? 230 / letters.length : typeSpeed(lang);
    t += fast ? 120 : 250;
    letters.forEach((_, i) => tl.at(t + speed * i, () => fig.label(box, letters.slice(0, i + 1).join(''))));
    t += speed * letters.length + (fast ? 80 : 210);
    app.toast.key(tl, t, ['Enter'], fast ? 220 : 490);
    tl.at(t + 45, () => { box.classList.remove('editing'); box.classList.add('sel'); });
    t += fast ? 260 : 630;
  }

  // 화살표 버튼은 종류 메뉴를 연다. 이후 A는 마지막으로 고른 종류를 쓴다.
  function drawArrow(index, from, to, vertical = false) {
    const first = index === 0, arrow = arrows[index];
    if (first) {
      let menu;
      const button = toolbar.button('arrow');
      t = clickOn(app, tl, t, button, { dur: 380, onClick() {
        const r = app.R(button);
        menu = contextMenu(app.frame, r.x, r.y + r.h + 4, [
          ...L.arrowTypes.map((label, id) => ({ id: String(id), label })),
          '-', { id: 'keep', label: L.keep },
        ]);
        menu.el.classList.add('dg-choice');
        menu.show();
      } });
      t = clickOn(app, tl, t + 310, () => menu.item('0'), {
        dur: 280, hover: on => menu.hot(on ? '0' : null),
        onClick() { menu.hide(); toolbar.set('arrow'); },
      });
    } else {
      app.toast.key(tl, t, ['A'], 490);
      tl.at(t + 45, () => toolbar.set('arrow'));
      t += 100;
    }
    const start = vertical ? [0.5, 1] : [1, 0.5], end = vertical ? [0.5, 0] : [0, 0.5];
    t = moveTo(app, tl, t, from, { fx: start[0], fy: start[1], dur: first ? 420 : 240 });
    tl.at(t, () => {
      clear();
      from.dataset.edge = vertical ? 'bottom' : 'right';
      to.dataset.edge = vertical ? 'top' : 'left';
      from.classList.add('pin');
      arrow.classList.add('on');
    });
    t = app.pointer.drag(tl, t, spot(app, from, ...start), spot(app, to, ...end), first ? 500 : 230,
      p => { arrow.style.transform = p === 1 ? '' : `scale${vertical ? 'Y' : 'X'}(${p})`; });
    tl.at(t - 85, () => to.classList.add('pin'));
    tl.at(t + 25, () => finish());
    t += first ? 420 : 170;
  }

  drawBox(fig.tops[0], D.top[0], 'first');
  drawBox(fig.tops[1], D.top[1], 'double');
  drawArrow(0, fig.tops[0], fig.tops[1]);
  drawBox(fig.tops[2], D.top[2]);
  drawArrow(1, fig.tops[1], fig.tops[2]);
  fig.bottoms.forEach((box, i) => drawBox(box, D.bottom[i]));
  fig.bottoms.forEach((box, i) => drawArrow(2 + i, fig.tops[i], box, true));

  t = clickOn(app, tl, t + 370, ed.done, { dur: 580, hover: on => ed.done.classList.toggle('hot', on), onClick: insert });
  app.pointer.hide(tl, t);
  return { hold: 2200 };
}

/* ---------- 노트 옆 브라우저 ---------- */
function browser(ctx) {
  const { tl, S, lang } = ctx, N = S.scenes.note, B = S.scenes.browser;
  const app = noteApp(ctx, [...N.blocks.slice(0, 4), { kind: 'p', text: N.browserLine, typed: true }], { panel: false, titlebar: true });
  const doc = app.doc, extra = doc.lines.at(-1);
  extra.el.hidden = true;
  const br = buildBrowser(S);
  let t = clickOn(app, tl, 500, app.globe, { dur: 700, hover: on => app.globe.classList.toggle('hot', on) });
  tl.at(t, () => { app.center.classList.add('split'); app.center.appendChild(br.el); app.globe.classList.add('hot'); });
  focusAt(app, tl, t, br.el, 0);
  t = clickOn(app, tl, t + 600, br.address, { dur: 600, onClick: () => br.address.classList.add('focus') });
  let typed = [];
  const q = [...B.query];
  q.forEach((_, i) => tl.at(t + 200 + i * typeSpeed(lang), () => { if (!typed.length) typed = br.type(B.query); typed[i]?.classList.add('on'); }));
  t += 200 + q.length * typeSpeed(lang) + 350;
  app.toast.key(tl, t, ['Enter'], 700);
  tl.at(t + 40, () => br.address.classList.remove('focus'));
  t = tl.during(t + 60, 900, p => br.load(p));
  tl.at(t, () => { br.load(0); br.open(); });
  app.toast.key(tl, t + 900, ['⌘', '+'], 900);
  tl.at(t + 960, () => br.setZoom(125));
  // 찾은 내용을 노트에 적는다
  focusAt(app, tl, t + 2000, doc.el, 0);
  tl.at(t + 2000, () => { extra.el.hidden = false; extra.caretOn(); });
  t = typeChars(tl, t + 2100, extra.chars, typeSpeed(lang));
  tl.at(t + 300, () => extra.caretOff());
  app.pointer.hide(tl, t);
  return { hold: 2000 };
}

/* ---------- 노트 옆 브라우저에서 영어 문장 번역, 읽은 내용은 노트에 ---------- */
// web: 열려 있는 영어 웹페이지에서 바로 번역.
// pdf: 검색 → 결과에서 PDF 논문 → 읽기 모드(browser_pdf.rs) → 같은 방법으로 번역.
// 공통: 문장 드래그 → 선택 오른쪽 아래 '번역' 단추 → 문장마다 아래에 한국어 번역 줄 → 옆 노트에 정리
function browserTranslate(ctx, { pdf = false } = {}) {
  const { tl, S, lang } = ctx, N = S.scenes.note, P = pdf ? S.scenes.paper : S.scenes.webpage;
  const app = noteApp(ctx, [{ kind: 'p', text: N.blocks[0].text }, { kind: 'h2', text: P.noteHeading }, N.blocks[2], N.blocks[3], { kind: 'ul', text: P.noteLine, typed: true }], { panel: false, titlebar: true });
  const doc = app.doc, line = doc.lines.at(-1);
  line.el.hidden = true;
  const br = buildBrowser(S);
  const rd = readerPage(P, { pdf });
  const pill = translatePill(br.view$);
  tl.at(0, () => { app.center.classList.add('split'); app.center.appendChild(br.el); app.globe.classList.add('hot'); });
  focusAt(app, tl, 0, br.el, 0);
  let t = 0;
  if (pdf) {
    // 주소창에 검색어 → 결과에서 PDF 논문을 연다
    t = clickOn(app, tl, 400, br.address, { dur: 600, onClick: () => br.address.classList.add('focus') });
    let typed = [];
    const q = [...P.query], sp = 34;
    q.forEach((_, i) => tl.at(t + 200 + i * sp, () => { if (!typed.length) typed = br.type(P.query); typed[i]?.classList.add('on'); }));
    t += 200 + q.length * sp + 300;
    app.toast.key(tl, t, ['Enter'], 700);
    tl.at(t + 40, () => br.address.classList.remove('focus'));
    t = tl.during(t + 60, 700, p => br.load(p));
    const res = browserResults(P.results);
    tl.at(t, () => { br.load(0); br.view(res.el); br.go(P.query, P.searchUrl); });
    t = clickOn(app, tl, t + 500, () => res.items[0].querySelector('.bt'), { dur: 600, fx: .3, hover: on => res.items[0].classList.toggle('hot', on) });
    t = tl.during(t, 800, p => br.load(p));
    tl.at(t, () => { br.load(0); br.view(rd.el); br.go(P.tab, P.url); br.pdfMode(true); });
  } else {
    tl.at(0, () => { br.view(rd.el); br.go(P.tab, P.url); });
  }
  // 첫 두 문장을 드래그해 고른다
  const n = rd.sentences[0].chars.length + rd.sentences[1].chars.length - 1;
  const at = (i, fx) => () => { const r = app.R(rd.chars[i]); return [r.x + r.w * fx, r.y + r.h * .6]; };
  app.pointer.show(tl, t + 600);
  t = app.pointer.moveTo(tl, t + 600, at(0, 0), 500);
  t = app.pointer.drag(tl, t + 80, at(0, 0), at(n - 1, 1), 1100, p => {
    const count = Math.round(p * n);
    rd.chars.forEach((c, i) => c.classList.toggle('sel', i < count));
  });
  // 선택 오른쪽 아래에 번역 단추
  const pillAt = () => { const v = app.R(br.view$), r = app.R(rd.chars[n - 1]); return [Math.max(8, Math.min(r.x - v.x - 40, v.w - 86)), r.y - v.y + r.h + 6]; };
  tl.at(t + 150, () => { const [x, y] = pillAt(); pill.show(x, y); });
  t = clickOn(app, tl, t + 500, () => pill.el, { dur: 450, onClick: () => pill.loading(true) });
  tl.at(t + 1100, () => { pill.loading(false); pill.hide(); rd.chars.forEach(c => c.classList.remove('sel')); });
  const rows = P.translations.length;
  P.translations.forEach((text, i) => tl.at(t + 1150 + i * 260, () => rd.addRow(i, text, { last: i === rows - 1, many: rows > 1 })));
  t += 1150 + rows * 260 + 1200;
  // 읽은 내용을 옆 노트에 적는다
  focusAt(app, tl, t, doc.el, 0);
  t = clickOn(app, tl, t, () => doc.lines.at(-2).el, { dur: 600, fx: .95 });
  tl.at(t, () => { line.el.hidden = false; line.caretOn(); });
  app.pointer.hide(tl, t + 100);
  t = typeChars(tl, t + 150, line.chars, typeSpeed(lang));
  tl.at(t + 300, () => line.caretOff());
  return { hold: 2600 };
}

/* ---------- 노트의 웹 링크를 옆 브라우저에서 ---------- */
function browserLink(ctx) {
  const { tl, S } = ctx, N = S.scenes.note, F = S.scenes.fmt, B = S.scenes.browser;
  const app = noteApp(ctx, [{ kind: 'h2', text: F.heading }, { kind: 'p', text: N.blocks[0].text }, { kind: 'p', text: F.linkLine }], { panel: false, titlebar: true });
  const L = app.doc.lines[2];
  const [a, b] = L.range(F.linkWord);
  markRange(L.chars, a, b, 'a');
  const br = buildBrowser(S);
  focusAt(app, tl, 0, L.el, 40);
  let t = clickOn(app, tl, 600, () => L.chars[Math.floor((a + b) / 2)], { dur: 800 });
  tl.at(t, () => { app.center.classList.add('split'); app.center.appendChild(br.el); app.globe.classList.add('hot'); br.go(B.title, B.url); });
  focusAt(app, tl, t, br.el, 0);
  t = tl.during(t + 100, 900, p => br.load(p));
  tl.at(t, () => { br.load(0); br.open(); });
  app.pointer.hide(tl, t + 400);
  return { hold: 2600 };
}

export const noteScenes = {
  'browser-translate': ctx => browserTranslate(ctx),
  'browser-pdf': ctx => browserTranslate(ctx, { pdf: true }),
  'browser-link': browserLink,
  'note-slash': ctx => table(ctx, { viaSlash: true }),
  table: ctx => table(ctx),
  diagram,
  browser,
  bold: ctx => inlineFormat(ctx, ['⌘', 'B'], 'b'),
  italic: ctx => inlineFormat(ctx, ['⌘', 'I'], 'i'),
  underline: ctx => inlineFormat(ctx, ['⌘', 'U'], 'u'),
  strike: ctx => inlineFormat(ctx, ['⌘', '⇧', 'S'], 's'),
  'inline-code': ctx => inlineFormat(ctx, ['⌘', '⇧', 'E'], 'code', 'code', 'formula'),
  mark: ctx => inlineFormat(ctx, ['⌘', '⇧', 'H'], 'mark'),
  link: linkScene,
  headings,
  bullet,
  numbered,
  checklist,
  quote,
  codeblock: codeBlock,
  blocks,
  expand,
  markdown,
};
