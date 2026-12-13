// 구술 면접 장면(interview.rs, interview_finish.rs). 폴더를 우클릭해 시작하고, 질문 카드에 말로 답하면
// 꼬리 질문이 이어진다. 끝나면 답을 자료와 비교한 결과 노트(core interview.rs render)가 '작성 중 → AI'에 들어간다.
import { buildApp, buildInterview, finishCard, voicePill, plain } from './frames.js';
import { UI } from './ui-labels.js';
import { clickOn, focusAt, folderMenu, menuPick } from './kit.js';

const V = UI.interview;
const ivApp = (ctx, opts = {}) => buildApp(ctx.root, {
  S: ctx.S, reduced: ctx.reduced, kind: ctx.kind || 'pane',
  panel: { mode: 'materials', selected: 'note', ...opts.panel }, doc: opts.doc === false ? null : { blocks: ctx.S.scenes.note.blocks },
});
const on = c => c.classList.add('on');

/** 질문 카드에 질문이 뜬다(빠르게 흘려 보인다) */
function ask(iv, tl, t, head, text) {
  let chars = [];
  tl.at(t, () => { chars = iv.question(head, text, { typed: true }); iv.status(V.hint); });
  const n = [...plain(text)].length;
  for (let i = 0; i < n; i += 4) { const k = i; tl.at(t + 40 + (i / 4) * 22, () => chars.slice(k, k + 4).forEach(on)); }
  return t + 40 + Math.ceil(n / 4) * 22;
}
/** 면접 카드 열기: 준비 중 → 질문 1 */
function openInterview(app, S, tl, t) {
  const D = S.scenes.interview;
  let iv;
  t = menuPick(app, tl, t, app.panel.row('f2'), folderMenu(D.materials.length), 'explain', {
    onOpen: () => app.panel.select('f2'),
    onPick: () => {
      iv = buildInterview(S);
      app.show(iv.el);
      iv.question(V.preparing, V.preparingBody); iv.qcard.classList.add('wait');
      iv.status(V.starting);
    },
  });
  focusAt(app, tl, t, () => iv.el, 0);
  app.pointer.hide(tl, t + 200);
  t = ask({ question: (...a) => iv.question(...a), status: x => iv.status(x) }, tl, t + 1900, V.head(1), D.q1);
  return { t, iv: () => iv };
}
/** ⌘E로 말하고 다시 ⌘E → 글로 옮겨 보내면 꼬리 질문 */
function speak(app, S, tl, t, getIv) {
  const D = S.scenes.interview;
  const iv = () => getIv();
  const pill = voicePill(app.frame);
  app.toast.key(tl, t, ['⌘', 'E'], 800);
  tl.at(t, () => { pill.show(); iv().speakBtn.classList.add('rec'); });
  tl.at(t + 900, () => iv().meta(1, '0:09'));
  tl.at(t + 2000, () => iv().meta(1, '0:18'));
  t += 2900;
  app.toast.key(tl, t, ['⌘', 'E'], 800);
  tl.at(t + 60, () => { pill.text(UI.voice.transcribing); iv().speakBtn.classList.remove('rec'); });
  t += 900;
  let chars = [];
  tl.at(t, () => { pill.hide(); chars = iv().answer(D.a1); });
  const n = [...D.a1].length;
  for (let i = 0; i < n; i += 3) { const k = i; tl.at(t + 20 + (i / 3) * 14, () => chars.slice(k, k + 3).forEach(on)); }
  t += 20 + Math.ceil(n / 3) * 14 + 500;
  tl.at(t, () => iv().status(V.sending));
  t += 700;
  tl.at(t, () => { iv().clearAnswer(); iv().question(V.head(2), V.picking); iv().qcard.classList.add('wait'); iv().status(V.next); iv().history(V.history(1, D.q1)); iv().meta(2, D.time1); });
  t += 1600;
  return ask({ question: (...a) => iv().question(...a), status: x => iv().status(x) }, tl, t, V.head(2, true), D.q2);
}

/** 결과 노트 블록(core interview.rs render 순서) */
function resultBlocks(S) {
  const D = S.scenes.interview, R = D.result, X = V.sections;
  const blocks = [
    { kind: 'quote', text: V.resultHead(R.date, 2, D.materials) },
    { kind: 'h2', text: X.summary },
    { kind: 'p', text: R.summary },
    { kind: 'h2', text: X.concepts },
  ];
  for (const st of ['missing', 'partial', 'explained']) {
    const group = R.concepts.filter(c => c[0] === st);
    if (!group.length) continue;
    blocks.push({ kind: 'h3', text: X[st], mark: st });
    group.forEach(([, name, q, note]) => blocks.push({ kind: 'ul', text: `**${name}** (${V.asked(q)}) — ${note}` }));
  }
  blocks.push({ kind: 'h2', text: X.fix, mark: 'fix' });
  blocks.push({ kind: 'ul', text: V.said + R.fix.said });
  blocks.push({ kind: 'p', text: V.source + R.fix.source, opts: { indent: 1 } });
  blocks.push({ kind: 'quote', text: `${R.fix.quote} — ${R.fix.from}`, opts: { indent: 1 } });
  blocks.push({ kind: 'h2', text: X.again });
  R.again.forEach((q, i) => blocks.push({ kind: 'ol', text: q, opts: { n: i + 1 } }));
  blocks.push({ kind: 'h2', text: X.speech, mark: 'speech' });
  blocks.push({ kind: 'quote', text: V.speechNote(R.speech.length) });
  blocks.push({ kind: 'table', rows: [V.speechCols, ...R.speech.map(([q, time, pace, pauses, sentences]) => [q, time, V.pace(pace), V.pauses(pauses), sentences])], mark: 'table' });
  blocks.push({ kind: 'h3', text: X.byQuestion });
  blocks.push({ kind: 'ul', text: `**${V.asked(R.byQuestion.n)}** · ${V.structure[R.byQuestion.structure]} — ${R.byQuestion.note}`, mark: 'by' });
  blocks.push({ kind: 'quote', text: V.tryOpening + R.byQuestion.rewrite, opts: { indent: 1 }, mark: 'rewrite' });
  return blocks;
}
function showResult(app, S) {
  const R = S.scenes.interview.result, blocks = resultBlocks(S);
  const doc = app.showDoc({ title: R.title, sub: `${UI.drafts} · ${UI.suggest.chips.ai}`, meta: '', blocks });
  const save = doc.el.querySelectorAll('.da')[1];
  save.textContent = UI.suggest.links.register;
  doc.marks = {};
  blocks.forEach((b, i) => { if (b.mark) doc.marks[b.mark] = doc.lines[i]; });
  app.panel.drafts('ai', [{ title: R.title, when: R.date, hot: true }]);
  return doc;
}
/** 결과 노트를 표시한 블록(제목)이 맨 위에 오도록 내린다. 윗줄이 반쯤 걸쳐 보이지 않게 제목 위 여백만 남긴다 */
const scrollToMark = (app, doc, mark) => doc.scrollTo(Math.max(0, app.R(doc.marks[mark].el).y - app.R(doc.flow).y + 4));

/* ---------- 장면 ---------- */
function start(ctx) {
  const { tl, S } = ctx;
  const app = ivApp(ctx);
  focusAt(app, tl, 0, app.panel.el, 0);
  openInterview(app, S, tl, 400);
  return { hold: 2600 };
}

/** 첫 화면 '구술 면접' 장: 시작 → 말로 답하기 → 꼬리 질문 */
function flow(ctx) {
  const { tl, S } = ctx;
  const app = ivApp(ctx);
  focusAt(app, tl, 0, app.panel.el, 0);
  const o = openInterview(app, S, tl, 400);
  speak(app, S, tl, o.t + 900, o.iv);
  return { hold: 2600 };
}

function voice(ctx) {
  const { tl, S } = ctx, D = S.scenes.interview;
  const app = ivApp(ctx, { doc: false });
  const iv = buildInterview(S);
  app.show(iv.el);
  iv.question(V.head(1), D.q1);
  iv.status(V.hint);
  focusAt(app, tl, 0, iv.el, 0);
  speak(app, S, tl, 700, () => iv);
  return { hold: 2600 };
}

/** 결과 만들기 → 알림 카드 → 열기 → 결과 노트 */
function result(ctx) {
  const { tl, S } = ctx, D = S.scenes.interview;
  const app = ivApp(ctx, { doc: false });
  const iv = buildInterview(S);
  app.show(iv.el);
  iv.question(V.complete, V.completeBody);
  iv.status(V.completeStatus);
  iv.history(V.history(2, D.q2));
  iv.meta(2, D.time2);
  iv.el.querySelector('.iv-btns').hidden = true;
  iv.endBtn.textContent = V.makeResult; iv.endBtn.classList.add('primary');
  focusAt(app, tl, 0, iv.el, 0);
  let fc, doc;
  let t = clickOn(app, tl, 400, iv.endBtn, { dur: 700 });
  tl.at(t, () => {
    fc = finishCard(app.frame, 0, 0);
    fc.el.style.left = app.frame.offsetWidth - fc.el.offsetWidth - 16 + 'px';
    fc.el.style.top = app.frame.offsetHeight - fc.el.offsetHeight - 16 + 'px';
    requestAnimationFrame(() => fc.show());
  });
  focusAt(app, tl, t + 60, () => fc.el, 30);
  tl.at(t + 2300, () => {
    fc.done();
    fc.el.style.top = app.frame.offsetHeight - fc.el.offsetHeight - 16 + 'px';
    app.panel.setSuggestions(1);
  });
  t = clickOn(app, tl, t + 3000, () => fc.open, { dur: 600 });
  tl.at(t, () => { fc.hide(); doc = showResult(app, S); });
  focusAt(app, tl, t + 40, () => doc.el, 0);
  app.pointer.hide(tl, t + 200);
  tl.at(t + 2600, () => scrollToMark(app, doc, 'fix'));
  tl.at(t + 5200, () => doc.scrollTo(0));
  tl.wait(t, 5600);
  return { hold: 1400 };
}

/** 결과 노트의 말하기 점검: 질문마다 말한 시간·빠르기·멈춤과 짜임 */
function speech(ctx) {
  const { tl, S } = ctx;
  const app = ivApp(ctx, { doc: false });
  const doc = showResult(app, S);
  focusAt(app, tl, 0, doc.el, 0);
  tl.at(500, () => scrollToMark(app, doc, 'speech'));
  const table = doc.marks.table.el;
  tl.at(1800, () => table.querySelectorAll('tr')[2]?.classList.add('mark'));
  tl.at(3200, () => { doc.marks.by.el.classList.add('marked'); doc.marks.rewrite.el.classList.add('marked'); });
  tl.wait(3200, 1600);
  return { hold: 2200 };
}

export const interviewScenes = {
  'interview-start': start,
  'interview-flow': flow,
  'interview-voice': voice,
  'interview-result': result,
  'interview-speech': speech,
};
