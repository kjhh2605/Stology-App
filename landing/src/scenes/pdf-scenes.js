// PDF·슬라이드 필기 장면. 강의 PDF 카드(pdf_annotations.rs 도구 막대 순서)를 재현한 프레임에서
// 포인터가 도구를 고르고 페이지 위에 그린다. 필기는 같은 PDF에 저장되고 상태 줄이 '저장 중 → PDF에 저장됨'으로 바뀐다.
import { rectIn } from './runtime.js';
import { buildApp, setHighlight, addAnno, setRect, addNote, addPath, addMarquee, analysisDialog, menubar, sharePopover, richChars } from './frames.js';
import { UI } from './ui-labels.js';
import { typeSpeed, clickOn, focusAt, docMenu, menuPick } from './kit.js';

const NOTE_W = 150;

function pdfApp(ctx, { tool = 'read', which = 'pdf', selected } = {}) {
  const app = buildApp(ctx.root, { S: ctx.S, reduced: ctx.reduced, kind: ctx.kind || 'pane', panel: { mode: 'materials', selected: selected ?? which } });
  const pdf = app.showPdf({ tool, which });
  return ctxOf(ctx, app, pdf);
}
function ctxOf(ctx, app, pdf) {
  return {
    app, pdf, tl: ctx.tl, S: ctx.S, lang: ctx.lang,
    /** 페이지 좌표(필기 층) */
    pg: el => rectIn(pdf.page, el),
    /** 페이지 좌표 → 프레임 좌표(포인터 목표). 움직이는 순간에 읽는다 */
    at: (x, y) => () => { const p = app.R(pdf.page); return [p.x + x, p.y + y]; },
  };
}
const figure = c => c.pg(c.pdf.fig.querySelector('svg'));
/** 메모 자리: 그림 오른쪽의 빈 여백 */
function noteSpot(c) {
  const f = figure(c), x = f.x + f.w + 14;
  return { x, y: f.y + 12, w: Math.min(NOTE_W, c.pdf.page.clientWidth - x - 10) };
}
/** 메모에서 그림 속 6월 지구로 가는 펜 화살표 */
function arrowTo(c, spot) {
  const f = figure(c), k = f.w / 260;
  const ex = f.x + 240 * k, ey = f.y + 38 * k, sx = spot.x - 5, sy = spot.y + 9;
  return { d: `M${sx} ${sy} C ${sx - 12} ${sy + 2}, ${ex + 14} ${ey - 8}, ${ex} ${ey} M${ex + 7} ${ey - 6} L${ex} ${ey} L${ex + 8} ${ey + 3}`, from: [sx, sy], to: [ex, ey] };
}
/** 첫 줄 아래 손글씨 밑줄 */
function underline(c, el) {
  const r = c.pg(el), y = r.y + Math.min(r.h, 21) - 1, x0 = r.x + 2, x1 = r.x + r.w - 2;
  return { d: `M${x0} ${y} C ${x0 + (x1 - x0) * .3} ${y + 3}, ${x0 + (x1 - x0) * .65} ${y - 2}, ${x1} ${y + 1}`, from: [x0, y], to: [x1, y + 1] };
}

function pickTool(c, t, id) {
  return clickOn(c.app, c.tl, t, () => c.pdf.toolbar.button(id), { dur: 520, onClick: () => c.pdf.toolbar.set(id) }) + 60;
}
function saved(c, t) {
  c.tl.at(t, () => c.pdf.setStatus(UI.pdfSaving, true));
  c.tl.at(t + 700, () => c.pdf.setStatus(UI.pdfSaved));
  return t + 700;
}
function pointAt(c, t, x, y, dur = 480) {
  c.app.pointer.show(c.tl, t);
  return c.app.pointer.moveTo(c.tl, t, c.at(x, y), dur);
}
/** 강조 도구로 줄을 끈다 */
function dragHighlight(c, t, el, dur = 1000) {
  const r = c.pg(el), y = r.y + Math.min(r.h, 21) / 2;
  t = pointAt(c, t, r.x - 2, y);
  return c.app.pointer.drag(c.tl, t + 120, c.at(r.x - 2, y), c.at(r.x + r.w + 2, y), dur, p => setHighlight(el, p));
}
/** 네모를 끌어 그린다(영역·박스·영역 선택) */
function dragRect(c, t, el, [x0, y0, x1, y1], dur = 950) {
  t = pointAt(c, t, x0, y0);
  return c.app.pointer.drag(c.tl, t + 120, c.at(x0, y0), c.at(x1, y1), dur, p => setRect(el, x0, y0, (x1 - x0) * p, (y1 - y0) * p));
}
/** 펜 경로를 그린다 */
function drawPen(c, t, path, dur = 800) {
  const pen = addPath(c.pdf.svg, path.d);
  t = pointAt(c, t, ...path.from, 400);
  return { pen, t: c.app.pointer.drag(c.tl, t + 100, c.at(...path.from), c.at(...path.to), dur, p => pen.draw(p)) };
}
/** 메모를 누른 자리에 만들고 글자를 친다 */
function typeNote(c, t, spot, text) {
  let note;
  c.tl.at(t, () => { note = addNote(c.pdf.layer, spot.x, spot.y, text, { width: spot.w }); note.caretOn(); });
  const n = [...text].length, sp = typeSpeed(c.lang);
  for (let i = 0; i < n; i++) c.tl.at(t + 280 + i * sp, () => note?.chars[i]?.classList.add('on'));
  const end = t + 280 + n * sp + 250;
  c.tl.at(end, () => note?.caretOff());
  return { end, note: () => note };
}
/** 이미 해 둔 필기 */
function existing(c, which) {
  const out = {}, P = c.S.scenes.pdf, spot = noteSpot(c);
  if (which.includes('hl')) { setHighlight(c.pdf.p[1], 1); out.hl = c.pdf.p[1]; }
  if (which.includes('note')) out.note = addNote(c.pdf.layer, spot.x, spot.y, P.note, { typed: false, width: spot.w });
  if (which.includes('pen')) { out.pen = addPath(c.pdf.svg, underline(c, c.pdf.p[0]).d); out.pen.draw(1); }
  if (which.includes('box')) {
    const a = c.pg(c.pdf.h2), b = c.pg(c.pdf.pWrap[2]);
    out.box = addAnno(c.pdf.layer, 'box', a.x - 8, a.y - 4, Math.min(c.pdf.page.clientWidth - a.x - 4, b.w + 16), b.y + b.h - a.y + 8);
  }
  out.spot = spot;
  return out;
}

/* ---------- 장면 ---------- */
/** 강조 → 메모 → 펜 화살표. 첫 화면 '필기' 장과 기능 탭에 쓴다 */
function annotate(ctx) {
  const c = pdfApp(ctx), { tl, pdf, app } = c;
  focusAt(app, tl, 0, pdf.page, 4);
  let t = pickTool(c, 300, 'highlight');
  t = dragHighlight(c, t, pdf.p[1], 950);
  t = saved(c, t + 80);
  const spot = noteSpot(c);
  t = pickTool(c, t - 300, 'note');
  t = pointAt(c, t, spot.x + 12, spot.y + 8, 520);
  t = app.pointer.click(tl, t + 60);
  t = typeNote(c, t, spot, c.S.scenes.pdf.note).end;
  t = pickTool(c, t + 150, 'pen');
  t = drawPen(c, t, arrowTo(c, spot), 700).t;
  saved(c, t + 80);
  app.pointer.hide(tl, t + 700);
  return { hold: 2300 };
}

function highlight(ctx) {
  const c = pdfApp(ctx), { tl, pdf } = c;
  focusAt(c.app, tl, 0, pdf.page, 4);
  let t = pickTool(c, 300, 'highlight');
  t = dragHighlight(c, t, pdf.p[2], 1100);
  saved(c, t + 100);
  return { hold: 1800 };
}

function area(ctx) {
  const c = pdfApp(ctx), { tl, pdf } = c;
  focusAt(c.app, tl, 0, pdf.page, 4);
  const f = figure(c), r = [f.x - 6, f.y - 5, f.x + f.w + 6, f.y + f.h + 5];
  const box = addAnno(pdf.layer, 'area', r[0], r[1], 0, 0);
  let t = pickTool(c, 300, 'area');
  t = dragRect(c, t, box, r, 1000);
  saved(c, t + 100);
  return { hold: 1800 };
}

function boxScene(ctx) {
  const c = pdfApp(ctx), { tl, pdf } = c;
  focusAt(c.app, tl, 0, pdf.page, 4);
  const a = c.pg(pdf.h2), b = c.pg(pdf.pWrap[2]);
  const r = [a.x - 8, a.y - 4, Math.min(pdf.page.clientWidth - 6, a.x + b.w + 10), b.y + b.h + 5];
  const box = addAnno(pdf.layer, 'box', r[0], r[1], 0, 0);
  let t = pickTool(c, 300, 'box');
  t = dragRect(c, t, box, r, 1000);
  saved(c, t + 100);
  return { hold: 1800 };
}

function noteScene(ctx) {
  const c = pdfApp(ctx), { tl, pdf, app } = c;
  focusAt(app, tl, 0, pdf.page, 4);
  const spot = noteSpot(c);
  let t = pickTool(c, 300, 'note');
  t = pointAt(c, t, spot.x + 12, spot.y + 8, 520);
  t = app.pointer.click(tl, t + 60);
  t = typeNote(c, t, spot, c.S.scenes.pdf.note).end;
  saved(c, t + 100);
  app.pointer.hide(tl, t + 300);
  return { hold: 1800 };
}

function pen(ctx) {
  const c = pdfApp(ctx), { tl, pdf } = c;
  focusAt(c.app, tl, 0, pdf.page, 4);
  const { spot } = existing(c, ['note']);
  let t = pickTool(c, 300, 'pen');
  t = drawPen(c, t, underline(c, pdf.p[0]), 900).t;
  t = drawPen(c, t + 200, arrowTo(c, spot), 700).t;
  saved(c, t + 100);
  return { hold: 1800 };
}

/** 글 위를 가린 메모를 그림 옆 빈자리로 옮긴다 */
function move(ctx) {
  const c = pdfApp(ctx, { tool: 'select' }), { tl, pdf, app } = c;
  focusAt(app, tl, 0, pdf.page, 4);
  const { note, spot } = existing(c, ['hl', 'note']);
  const line = c.pg(pdf.pWrap[2]), from = { x: spot.x - 30, y: line.y - 4 };
  Object.assign(note.el.style, { left: from.x + 'px', top: from.y + 'px' });
  let t = pointAt(c, 300, from.x + 40, from.y + 10, 600);
  t = c.app.pointer.click(tl, t + 80);
  tl.at(t, () => note.el.classList.add('selected'));
  const dx = spot.x - from.x, dy = spot.y - from.y;
  t = app.pointer.drag(tl, t + 350, c.at(from.x + 40, from.y + 10), c.at(spot.x + 40, spot.y + 10), 950, p => {
    note.el.style.left = from.x + dx * p + 'px'; note.el.style.top = from.y + dy * p + 'px';
  });
  saved(c, t + 100);
  tl.at(t + 1000, () => note.el.classList.remove('selected'));
  return { hold: 1600 };
}

/** 좁은 메모의 모서리 손잡이를 끌어 넓힌다 */
function resize(ctx) {
  const c = pdfApp(ctx, { tool: 'select' }), { tl, pdf, app } = c;
  focusAt(app, tl, 0, pdf.page, 4);
  const { note, spot } = existing(c, ['hl', 'note']);
  const narrow = 84;
  note.el.style.width = narrow + 'px';
  let t = pointAt(c, 300, spot.x + 30, spot.y + 10, 600);
  t = app.pointer.click(tl, t + 80);
  tl.at(t, () => note.el.classList.add('selected'));
  const corner = () => { const r = c.pg(note.el); return [r.x + r.w + 4, r.y + r.h + 4]; };
  let start;
  tl.at(t + 300, () => { start = corner(); });
  t = app.pointer.moveTo(tl, t + 320, () => { const p = app.R(pdf.page); return [p.x + start[0], p.y + start[1]]; }, 420);
  const grow = spot.w - narrow;
  t = app.pointer.drag(tl, t + 120, () => { const p = app.R(pdf.page); return [p.x + start[0], p.y + start[1]]; }, () => { const p = app.R(pdf.page); return [p.x + start[0] + grow, p.y + start[1] - 18]; }, 900, pr => {
    note.el.style.width = narrow + grow * pr + 'px';
  });
  saved(c, t + 100);
  tl.at(t + 1000, () => note.el.classList.remove('selected'));
  return { hold: 1600 };
}

/** 영역 선택으로 여러 필기를 한 번에 고른다 */
function marqueeAll(c, t) {
  const a = c.pg(c.pdf.pWrap[0]), spot = noteSpot(c), f = figure(c);
  const r = [a.x - 14, a.y - 8, c.pdf.page.clientWidth - 6, Math.max(f.y + 40, spot.y + 44)];
  const m = addMarquee(c.pdf.layer);
  setRect(m, r[0], r[1], 0, 0);
  t = pickTool(c, t, 'area-select');
  t = dragRect(c, t, m, r, 950);
  return { t, m };
}
function select(ctx) {
  const c = pdfApp(ctx), { tl, pdf } = c;
  focusAt(c.app, tl, 0, pdf.page, 4);
  const { note, hl, pen: line } = existing(c, ['hl', 'note', 'pen']);
  const { t, m } = marqueeAll(c, 300);
  tl.at(t + 60, () => { m.remove(); note.el.classList.add('selected'); hl.classList.add('picked'); line.el.classList.add('picked'); });
  return { hold: 2000 };
}

function edit(ctx) {
  const c = pdfApp(ctx, { tool: 'select' }), { tl, pdf, app } = c;
  focusAt(app, tl, 0, pdf.page, 4);
  const { note } = existing(c, ['hl', 'note']);
  const more = richChars(c.S.scenes.pdf.noteMore, true);
  let t = clickOn(app, tl, 300, note.el, { dur: 600, fx: .8, fy: .5 });
  t = app.pointer.click(tl, t);
  tl.at(t, () => { note.el.classList.add('selected'); more.forEach(ch => note.tx.appendChild(ch)); note.caretOn(); });
  const sp = typeSpeed(c.lang);
  more.forEach((ch, i) => tl.at(t + 400 + i * sp, () => ch.classList.add('on')));
  t += 400 + more.length * sp + 300;
  tl.at(t, () => { note.caretOff(); note.el.classList.remove('selected'); });
  saved(c, t + 100);
  return { hold: 1700 };
}

function del(ctx) {
  const c = pdfApp(ctx), { tl, pdf, app } = c;
  focusAt(app, tl, 0, pdf.page, 4);
  const { note, hl, pen: line } = existing(c, ['hl', 'note', 'pen']);
  let { t, m } = marqueeAll(c, 300);
  tl.at(t + 60, () => { m.remove(); note.el.classList.add('selected'); hl.classList.add('picked'); line.el.classList.add('picked'); });
  app.toast.key(tl, t + 800, ['⌫'], 800);
  tl.at(t + 860, () => { note.el.classList.add('gone'); hl.classList.remove('picked'); setHighlight(hl, 0); line.el.classList.add('gone'); });
  t = saved(c, t + 1000);
  app.toast.key(tl, t + 700, ['⌘', 'Z'], 900);
  tl.at(t + 760, () => { note.el.classList.remove('gone', 'selected'); setHighlight(hl, 1); line.el.classList.remove('gone', 'picked'); });
  saved(c, t + 900);
  return { hold: 1600 };
}

function undo(ctx) {
  const c = pdfApp(ctx), { tl, pdf, app } = c;
  focusAt(app, tl, 0, pdf.page, 4);
  let t = pickTool(c, 300, 'highlight');
  t = dragHighlight(c, t, pdf.p[2], 900);
  t = saved(c, t + 80);
  app.pointer.hide(tl, t);
  app.toast.key(tl, t + 500, ['⌘', 'Z'], 900);
  tl.at(t + 560, () => setHighlight(pdf.p[2], 0));
  t = saved(c, t + 700);
  app.toast.key(tl, t + 600, ['⌘', '⇧', 'Z'], 900);
  tl.at(t + 660, () => setHighlight(pdf.p[2], 1));
  saved(c, t + 800);
  return { hold: 1500 };
}

/** 발표 자료(PPTX)를 우클릭해 필기용 PDF를 만들고 바로 필기한다 */
function pptx(ctx) {
  const { tl, S } = ctx;
  const c0 = pdfApp(ctx, { selected: 'pdf' }), { app } = c0;
  const P = S.scenes.pptx;
  let c = c0;
  let t = menuPick(app, tl, 400, app.panel.row('pptx'), docMenu('pptx'), 'annotate', {
    onOpen: () => app.panel.select('pptx'),
    onPick: () => c0.pdf.setStatus(UI.pptx.preparing, true),
  });
  tl.at(t + 1100, () => c0.pdf.setStatus(UI.pptx.storing, true));
  tl.at(t + 1900, () => {
    app.panel.addRow('f2', { key: 'pptxpdf', name: P.file, type: 'pdf' });
    app.panel.select('pptxpdf');
    const pdf = app.showPdf({ which: 'pptx' });
    pdf.setStatus(UI.pptx.done);
    c = ctxOf(ctx, app, pdf);
  });
  focusAt(app, tl, t + 1950, () => c.pdf.page, 4);
  // 새 PDF에 강조 한 줄. c는 새 카드로 바뀌므로 위치는 움직이는 순간에 읽는다
  t += 2500;
  t = clickOn(app, tl, t, () => c.pdf.toolbar.button('highlight'), { dur: 520, onClick: () => c.pdf.toolbar.set('highlight') }) + 60;
  let r;
  tl.at(t, () => { r = c.pg(c.pdf.p[2]); });
  const y = () => r.y + Math.min(r.h, 21) / 2;
  t = app.pointer.moveTo(tl, t + 10, () => c.at(r.x - 2, y())(), 460);
  t = app.pointer.drag(tl, t + 120, () => c.at(r.x - 2, y())(), () => c.at(r.x + r.w + 2, y())(), 950, p => setHighlight(c.pdf.p[2], p));
  tl.at(t + 100, () => c.pdf.setStatus(UI.pdfSaving, true));
  tl.at(t + 800, () => c.pdf.setStatus(UI.pdfSaved));
  return { hold: 1900 };
}

/** 파일 메뉴 → PDF 공유… : 최신 필기를 저장한 뒤 공유 창이 뜬다 */
function share(ctx) {
  const c = pdfApp(ctx), { tl, pdf, app, S } = c;
  existing(c, ['hl', 'note']);
  const mb = menubar(app.frame);
  let t = clickOn(app, tl, 400, mb.file, { dur: 650, onClick: () => mb.open() });
  t = clickOn(app, tl, t + 250, () => mb.item('share'), { dur: 420, fx: .35, hover: on => mb.hot(on ? 'share' : null) });
  tl.at(t - 40, () => { mb.close(); pdf.setStatus(UI.share.saving, true); });
  let pop;
  tl.at(t + 900, () => {
    pdf.setStatus(UI.share.done);
    const r = app.R(pdf.el);
    pop = sharePopover(app.frame, r.x + r.w - 214, r.y + 46, S.scenes.pdf.shareName);
    requestAnimationFrame(() => pop.el.classList.add('on'));
  });
  app.pointer.hide(tl, t + 900);
  tl.wait(t, 1200);
  return { hold: 2000 };
}

/** 자료 우클릭 → 분석: 무엇이 어디로 보내지는지 먼저 보여 준다 */
function analyze(ctx) {
  const c = pdfApp(ctx), { tl, pdf, app, S } = c;
  existing(c, ['hl', 'note']);
  let dlg;
  let t = menuPick(app, tl, 400, app.panel.row('pdf'), docMenu('pdf'), 'analyze', {
    onPick: () => { dlg = analysisDialog(app.frame, S.scenes.pdf.file); requestAnimationFrame(() => dlg.show()); },
  });
  t = clickOn(app, tl, t + 1500, () => dlg.start, { dur: 600, hover: on => dlg.start.classList.toggle('press', on) });
  tl.at(t - 40, () => { dlg.hide(); pdf.setStatus(UI.analysis.starting, true); });
  tl.at(t + 1100, () => pdf.setStatus(UI.analysis.running, true));
  app.pointer.hide(tl, t + 600);
  tl.wait(t, 1300);
  return { hold: 2200 };
}

export const pdfScenes = {
  'pdf-annotate': annotate,
  'pdf-highlight': highlight,
  'pdf-area': area,
  'pdf-box': boxScene,
  'pdf-note': noteScene,
  'pdf-pen': pen,
  'pdf-move': move,
  'pdf-resize': resize,
  'pdf-select': select,
  'pdf-edit': edit,
  'pdf-delete': del,
  'pdf-undo': undo,
  pptx,
  'pdf-share': share,
  'pdf-analyze': analyze,
};
