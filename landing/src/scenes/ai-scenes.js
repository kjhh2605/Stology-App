// 학습도우미(질문)와 정리 장면. 오른쪽 패널의 AI 탭(chat_panel.rs)과 자료 탭의 ✦ 정리 제안(main.rs)을 재현한다.
// 답변 글자는 실제 앱처럼 몇 글자씩 흘러 들어오고, 끝나면 관련 자료와 답 아래 버튼이 나타난다.
import { buildApp, plain, h, formatBar, modelMenu, effortMenu, suggestPopover, learningCard, consentAlert, voicePill, flash, orbitFigure } from './frames.js';
import { clearSelect } from './runtime.js';
import { UI } from './ui-labels.js';
import { typeSpeed, clickOn, focusAt, menuPick } from './kit.js';

const chatApp = (ctx, { mode = 'ai', doc = true, ...panel } = {}) => buildApp(ctx.root, {
  S: ctx.S, reduced: ctx.reduced, kind: ctx.kind || 'pane',
  panel: { mode, selected: 'note', ...panel },
  doc: doc ? { blocks: ctx.S.scenes.note.blocks } : null,
});
const on = c => c.classList.add('on');

/** 이미 끝난 대화 한 턴 */
function pastTurn(ai, q, paras, sources = []) {
  ai.user(q);
  const a = ai.answer(paras, { sources });
  a.chars.forEach(on); a.done();
  return a;
}
/** 입력창에 친다. 반환값은 다 친 시각 */
function compose(app, tl, t, text, speed) {
  const ai = app.panel.ai;
  let chars = [];
  tl.at(t, () => { chars = ai.type(text); ai.startTyping(); });
  const n = [...plain(text)].length;
  for (let i = 0; i < n; i++) tl.at(t + 120 + i * speed, () => { chars[i]?.classList.add('on'); if (!i) ai.ready(true); });
  return t + 120 + n * speed;
}
/** ⌘↩로 보낸다 */
function send(app, tl, t, text, { tag, onSend } = {}) {
  app.toast.key(tl, t, ['⌘', '↩'], 700);
  tl.at(t + 60, () => { const ai = app.panel.ai; ai.clear(); ai.clearChips(); ai.user(text, { tag }); onSend?.(); });
  return t + 400;
}
/** 답변이 흘러 들어온다. get()은 답 말풍선 API */
function answer(app, tl, t, paras, { sources = [], chunk = 3, every = 28 } = {}) {
  let a;
  tl.at(t, () => { a = app.panel.ai.answer(paras, { sources, status: true }); });
  const n = paras.reduce((s, p) => s + [...plain(p)].length, 0);
  t += 650;
  for (let i = 0; i < n; i += chunk) { const k = i; tl.at(t, () => a.chars.slice(k, k + chunk).forEach(on)); t += every; }
  tl.at(t + 80, () => a.done());
  return { end: t + 80, get: () => a };
}
/** 패널 아래쪽에 잠깐 뜨는 안내 */
function toast(app, tl, t, text, dur = 2200) {
  let f;
  tl.at(t, () => { f = flash(app.panel.el, text); requestAnimationFrame(() => f.show()); });
  tl.at(t + dur, () => f?.hide());
  return t + dur;
}
/** 메뉴를 기준 요소 위로 띄운다(입력창 아래 칩의 메뉴) */
function above(app, menu, anchor, dx = -6) {
  const r = app.R(anchor);
  menu.el.style.left = r.x + dx + 'px';
  menu.el.style.top = r.y - menu.el.offsetHeight - 6 + 'px';
  menu.el.style.transformOrigin = '0 100%';
}
function suggestionItems(S, which = [0, 1, 2]) {
  const O = S.scenes.organize, L = UI.suggest;
  return which.map(i => {
    const s = O.suggestions[i];
    const draft = s.chip !== 'pre';
    return { title: s.title, chip: L.chips[s.chip], desc: s.chip === 'draft' ? O.desc.draft : O.desc[s.signal], links: draft ? [L.links.register, L.links.edit, L.links.del] : [L.links.make, L.links.del] };
  });
}
function openSuggestions(app, tl, t, items) {
  let pop;
  t = clickOn(app, tl, t, app.panel.spark, { dur: 620, hover: v => app.panel.spark.classList.toggle('hot', v) });
  tl.at(t - 40, () => {
    const r = app.R(app.panel.spark);
    pop = suggestPopover(app.frame, 0, r.y + r.h + 8, items);
    pop.el.style.left = Math.max(8, r.x + r.w - pop.el.offsetWidth + 6) + 'px';
    pop.show();
  });
  return { t, pop: () => pop };
}
/** ‘학습도우미 정리’ 폴더에 새 노트가 들어간다 */
function register(app, S, title) {
  app.panel.row('ai')?.classList.add('open');
  const row = app.panel.addRow('ai', { key: 'reg-' + title.length, name: title, type: 'note' });
  app.panel.select(row.dataset.key);
  // 열어 둔 초안이면 이제 '학습도우미 정리'의 노트다
  const doc = app.doc;
  if (doc?.title?.textContent === title) {
    doc.sub.textContent = UI.docSub(UI.suggest.folder);
    const save = doc.el.querySelectorAll('.da')[1];
    if (save) { save.textContent = UI.save; save.classList.remove('hot'); }
  }
}

/* ---------- 질문 ---------- */
/** 글자를 드래그하고 Esc로 블록을 고른 뒤 ⌘L로 질문에 붙인다 */
function askBlocks(ctx) {
  const { tl, S, lang } = ctx, C = S.scenes.chat;
  const app = chatApp(ctx, { mode: 'materials' });
  const blocks = app.doc.lines.slice(2, 4), [b2, b3] = blocks;
  const tag = UI.chat.blocks(S.scenes.note.title, blocks.length);
  focusAt(app, tl, 0, app.doc.flow, 48);
  let t = 400;
  app.pointer.show(tl, t);
  t = app.pointer.moveTo(tl, t, app.C(b2.tx, 0, .5), 650);
  t = app.pointer.drag(tl, t + 120, app.C(b2.tx, 0, .5), app.C(b3.tx, 1, .5), 850, p => {
    const k2 = Math.min(1, p * 2), k3 = Math.max(0, p * 2 - 1);
    b2.chars.forEach((ch, i) => ch.classList.toggle('sel', i < Math.round(k2 * b2.chars.length)));
    b3.chars.forEach((ch, i) => ch.classList.toggle('sel', i < Math.round(k3 * b3.chars.length)));
  });
  let bar;
  app.pointer.hide(tl, t + 100);
  tl.at(t + 60, () => {
    // 본문을 확대하면 창 아래쪽이 잘리므로 두 키를 본문 바로 밑에 표시한다.
    if (app.cam.narrow) {
      const flow = app.R(app.doc.flow);
      app.toast.el.style.left = flow.x + flow.w / 2 + 'px';
      app.toast.el.style.bottom = app.frame.offsetHeight - flow.y - flow.h - 52 + 'px';
    }
    const r = app.R(b2.tx);
    bar = formatBar(app.frame, r.x, r.y - 38);
    bar.show();
  });
  app.toast.key(tl, t + 550, ['Esc'], 800);
  tl.at(t + 610, () => {
    bar.hide();
    blocks.forEach(l => { clearSelect(l.chars); l.block(); });
  });
  t += 1650;
  app.toast.key(tl, t, ['⌘', 'L'], 1000);
  tl.at(t + 60, () => {
    app.panel.switchTo('ai');
    app.panel.ai.chip(tag);
  });
  focusAt(app, tl, t + 550, app.panel.el, 0);
  tl.at(t + 1200, () => { app.toast.el.style.left = ''; app.toast.el.style.bottom = ''; });
  t = compose(app, tl, t + 1350, C.blockQ, typeSpeed(lang));
  t = send(app, tl, t + 300, C.blockQ, { tag });
  answer(app, tl, t + 200, C.blockA, { sources: C.sources });
  return { hold: 2600 };
}

/** 답 아래 관련 자료를 눌러 강의 PDF의 그 쪽을 연다 */
function askSources(ctx) {
  const { tl, S, lang } = ctx, C = S.scenes.chat;
  const app = chatApp(ctx);
  focusAt(app, tl, 0, app.panel.el, 0);
  let t = clickOn(app, tl, 300, app.panel.ai.field, { dur: 600 });
  t = compose(app, tl, t, C.question, typeSpeed(lang));
  t = send(app, tl, t + 300, C.question);
  const a = answer(app, tl, t + 200, C.answer, { sources: C.sources });
  const link = () => a.get().src.querySelector('.src-link');
  t = clickOn(app, tl, a.end + 700, link, { dur: 650, fx: .3, hover: v => link().classList.toggle('hot', v) });
  tl.at(t, () => {
    app.panel.select('pdf');
    const pdf = app.showPdf({});
    pdf.pWrap[2].classList.add('found');
  });
  focusAt(app, tl, t + 40, () => app.pdf.page, 4);
  app.pointer.hide(tl, t + 300);
  return { hold: 2400 };
}

/** 모델과 답변 강도를 고른다 */
function askModel(ctx) {
  const { tl, S, lang } = ctx, C = S.scenes.chat;
  const app = chatApp(ctx);
  focusAt(app, tl, 0, app.panel.el, 0);
  const chipM = app.panel.el.querySelector('.c-model'), chipE = app.panel.el.querySelector('.c-effort');
  let mm, em;
  const m = C.modelPick, e = C.effortPick;
  let t = clickOn(app, tl, 300, chipM, { dur: 700, hover: v => chipM.classList.toggle('hot', v) });
  tl.at(t - 40, () => { mm = modelMenu(app.frame, 0, 0, { current: 1 }); above(app, mm, chipM); mm.show(); });
  t = clickOn(app, tl, t + 700, () => mm.el.querySelector(`.mi[data-i="${m}"]`), { dur: 520, fx: .35, hover: v => mm.hot(v ? m : -1) });
  tl.at(t - 40, () => mm.pick(m));
  tl.at(t + 160, () => { mm.hide(); chipM.querySelector('span').textContent = UI.chat.modelMenu[m]; });
  t = clickOn(app, tl, t + 500, chipE, { dur: 520, hover: v => chipE.classList.toggle('hot', v) });
  tl.at(t - 40, () => { em = effortMenu(app.frame, 0, 0, C.effort, 0); above(app, em, chipE); em.show(); });
  t = clickOn(app, tl, t + 600, () => em.el.querySelector(`.mi[data-i="${e}"]`), { dur: 480, fx: .35, hover: v => em.hot(v ? e : -1) });
  tl.at(t + 120, () => { em.hide(); chipE.querySelector('span').textContent = C.effort[e]; });
  t = clickOn(app, tl, t + 500, app.panel.ai.field, { dur: 520 });
  t = compose(app, tl, t, C.question, typeSpeed(lang));
  t = send(app, tl, t + 300, C.question);
  answer(app, tl, t + 200, C.answer, { sources: C.sources });
  app.pointer.hide(tl, t);
  return { hold: 2200 };
}

/** ⌘E로 말하고 다시 ⌘E → 글로 옮겨 입력창에 들어간다 */
function askVoice(ctx) {
  const { tl, S } = ctx, C = S.scenes.chat;
  const app = chatApp(ctx);
  focusAt(app, tl, 0, app.panel.el, 0);
  const pill = voicePill(app.frame);
  let t = 500;
  app.toast.key(tl, t, ['⌘', 'E'], 800);
  tl.at(t, () => pill.show());
  t += 2700;
  app.toast.key(tl, t, ['⌘', 'E'], 800);
  tl.at(t + 60, () => pill.text(UI.voice.transcribing));
  t += 1100;
  let chars = [];
  tl.at(t, () => { pill.hide(); const ai = app.panel.ai; chars = ai.type(C.voiceQ); ai.startTyping(); ai.ready(true); });
  const n = [...C.voiceQ].length;
  for (let i = 0; i < n; i++) tl.at(t + 30 + i * 14, () => chars[i]?.classList.add('on'));
  t += 30 + n * 14 + 700;
  t = send(app, tl, t, C.voiceQ);
  answer(app, tl, t + 200, C.voiceA, { sources: C.sources.slice(0, 1) });
  return { hold: 2400 };
}

/** 이미지를 붙여 넣어 그림째로 묻는다(입력창 위 썸네일, 보낸 질문엔 [Image #1]) */
function askImage(ctx) {
  const { tl, S, lang } = ctx, C = S.scenes.chat;
  const app = chatApp(ctx);
  focusAt(app, tl, 0, app.panel.el, 0);
  const composer = app.panel.el.querySelector('.composer');
  const strip = h('div', 'att-strip');
  const tile = h('div', 'att-tile', `${orbitFigure(S.scenes.pdf.months)}<span class="nm">${UI.chat.imageTag(1)}</span>`);
  strip.appendChild(tile); strip.hidden = true;
  composer.before(strip);
  let t = 500;
  app.toast.key(tl, t, ['⌘', 'V'], 800);
  tl.at(t + 60, () => { strip.hidden = false; requestAnimationFrame(() => tile.classList.add('on')); });
  t = compose(app, tl, t + 800, C.imageQ, typeSpeed(lang));
  t = send(app, tl, t + 300, C.imageQ, { tag: `[${UI.chat.imageTag(1)}]`, onSend: () => { strip.hidden = true; } });
  answer(app, tl, t + 200, C.imageA);
  return { hold: 2400 };
}

/* ---------- 정리 ---------- */
/** 답 아래 ‘노트로 정리’ → ✦ 정리 제안 → 등록 */
function toNote(ctx) {
  const { tl, S } = ctx, C = S.scenes.chat, O = S.scenes.organize, L = UI.suggest;
  const app = chatApp(ctx);
  const a = pastTurn(app.panel.ai, C.question, C.answer, C.sources);
  focusAt(app, tl, 0, app.panel.el, 0);
  const act = a.act(2);
  let t = clickOn(app, tl, 400, act, { dur: 700, hover: v => act.classList.toggle('hot', v) });
  tl.at(t - 40, () => act.classList.add('done'));
  toast(app, tl, t, UI.chat.making, 2000);
  t = clickOn(app, tl, t + 1700, app.panel.tabs.materials, { dur: 600, onClick: () => app.panel.switchTo('materials') });
  tl.at(t + 250, () => app.panel.setSuggestions(1));
  const sp = openSuggestions(app, tl, t + 700, suggestionItems(S, [0]));
  t = clickOn(app, tl, sp.t + 1300, () => sp.pop().link(0, 0), { dur: 560, hover: v => sp.pop().link(0, 0).classList.toggle('hot', v) });
  tl.at(t - 40, () => sp.pop().item(0).classList.add('gone'));
  tl.at(t + 300, () => { sp.pop().hide(); app.panel.setSuggestions(0); register(app, S, O.draft); });
  toast(app, tl, t + 350, L.registered(O.draft, L.folder), 2600);
  app.pointer.hide(tl, t + 300);
  return { hold: 2600 };
}

/** 대화를 우클릭 → 대화 전체 정리 → 학습 노트 카드 → 초안 */
function wholeChat(ctx) {
  const { tl, S } = ctx, C = S.scenes.chat, O = S.scenes.organize, Ln = UI.learning;
  const app = chatApp(ctx);
  const ai = app.panel.ai;
  [[C.repeatQ, C.repeatA], [C.question, C.answer], [C.voiceQ, C.voiceA], [C.blockQ, C.blockA]].forEach(([q, p]) => pastTurn(ai, q, p));
  focusAt(app, tl, 0, app.panel.el, 0);
  let card;
  let t = menuPick(app, tl, 400, () => ai.msgs.lastElementChild, [{ id: 'whole', label: UI.ctx.wholeChat, icon: 'spark' }], 'whole', {
    onPick: () => { const r = app.R(app.panel.el); card = learningCard(app.frame, r.x + (r.w - 264) / 2, r.y + 96, { turns: O.turns, model: UI.chat.model, requests: O.requests }); requestAnimationFrame(() => card.show()); },
  });
  t = clickOn(app, tl, t + 1800, () => card.make, { dur: 600, hover: v => card.make.classList.toggle('press', v) });
  tl.at(t - 40, () => card.status(Ln.making));
  tl.at(t + 1700, () => card.hide());
  toast(app, tl, t + 1750, Ln.ready, 1900);
  t = clickOn(app, tl, t + 2300, app.panel.tabs.materials, { dur: 600, onClick: () => { app.panel.switchTo('materials'); app.panel.drafts('ai', [{ title: O.learning, when: O.learningWhen, hot: true }]); } });
  app.pointer.hide(tl, t + 400);
  return { hold: 2400 };
}

/** ✦ 정리 제안: 초안을 열어 고치고 등록한다 */
function suggestions(ctx) {
  const { tl, S } = ctx, O = S.scenes.organize, L = UI.suggest;
  const app = chatApp(ctx, { mode: 'materials', suggestions: 3 });
  app.panel.setSuggestions(3);
  const sp = openSuggestions(app, tl, 400, suggestionItems(S));
  let t = clickOn(app, tl, sp.t + 1700, () => sp.pop().link(0, 1), { dur: 600, hover: v => sp.pop().link(0, 1).classList.toggle('hot', v) });
  let save;
  tl.at(t - 40, () => {
    sp.pop().hide();
    const d = app.showDoc({ title: O.draft, sub: `${UI.drafts} · ${L.chips.draft}`, meta: '', blocks: O.draftBody });
    save = d.el.querySelectorAll('.da')[1];
    save.textContent = L.links.register;
    save.classList.add('hot');
  });
  focusAt(app, tl, t, () => app.doc.el, 0);
  t = clickOn(app, tl, t + 1900, () => save, { dur: 700 });
  tl.at(t, () => { app.panel.setSuggestions(2); register(app, S, O.draft); });
  focusAt(app, tl, t + 100, app.panel.el, 0);
  toast(app, tl, t + 100, L.registered(O.draft, L.folder), 2600);
  app.pointer.hide(tl, t + 300);
  return { hold: 2600 };
}

/** 같은 걸 또 물으면 앱이 먼저 정리해 둘지 묻는다 */
function autoOrganize(ctx) {
  const { tl, S, lang } = ctx, C = S.scenes.chat;
  const app = chatApp(ctx);
  const ai = app.panel.ai;
  pastTurn(ai, C.repeatQ, C.repeatA);
  pastTurn(ai, C.question, C.answer, C.sources);
  focusAt(app, tl, 0, app.panel.el, 0);
  let t = clickOn(app, tl, 300, ai.field, { dur: 600 });
  t = compose(app, tl, t, C.repeatQ, typeSpeed(lang));
  t = send(app, tl, t + 300, C.repeatQ);
  t = answer(app, tl, t + 200, C.repeatA).end;
  let dlg;
  tl.at(t + 500, () => { dlg = consentAlert(app.frame); requestAnimationFrame(() => dlg.show()); });
  focusAt(app, tl, t + 500, () => dlg.el, 10);
  const pick = () => dlg.button(1);
  t = clickOn(app, tl, t + 2000, pick, { dur: 600, hover: v => dlg.el.querySelectorAll('button').forEach(b => b.classList.toggle('hot', v ? b === pick() : b === dlg.button(0))) });
  tl.at(t, () => dlg.hide());
  focusAt(app, tl, t + 100, app.panel.el, 0);
  t = clickOn(app, tl, t + 900, app.panel.tabs.materials, { dur: 600, onClick: () => app.panel.switchTo('materials') });
  tl.at(t + 300, () => app.panel.setSuggestions(1));
  openSuggestions(app, tl, t + 900, suggestionItems(S, [1]));
  return { hold: 2600 };
}

export const aiScenes = {
  'ask-blocks': askBlocks,
  'ask-sources': askSources,
  'ask-model': askModel,
  'ask-voice': askVoice,
  'ask-image': askImage,
  'to-note': toNote,
  'whole-chat': wholeChat,
  suggestions,
  'auto-organize': autoOrganize,
};
