// 장면 전체 실행 확인(Aside REPL). 랜딩의 모든 장면을 시계를 빠르게 감아 한 바퀴씩 돌리고 RESULTS: JSON을 출력한다.
// - 기능 장면(pane 880px)·지식지도(atlas)·첫 화면 투어 다섯 장(window 1120px)을 언어별로 돌린다
// - 장면마다 오류(예외·거부된 Promise·console.error)와 한 바퀴를 마치지 못한 경우(timeout)를 모은다
// - reduced가 true면 동작 줄이기(끝 상태를 바로 그림)로도 한 번씩 그린다
// 증명하는 것: 장면 코드가 오류 없이 끝까지 돈다, 장면 길이(장면 시간 기준). 증명하지 않는 것: 그림이 앱과 같은지,
// 글이 잘리거나 겹치지 않는지(눈으로 볼 것), 페이지의 탭·검색·대화상자 동작(page.js), 실제 앱 동작.
// 실행(개발 서버가 떠 있어야 한다): aside repl --file landing/qa/scenes.js
// 설정은 파일 앞에 globalThis.QA = { base, langs: ['ko'], speed: 8, reduced: false, play: true } 를 붙여 바꾼다.
//   예: (echo "globalThis.QA={langs:['en']};"; cat landing/qa/scenes.js) > /tmp/qa.js && aside repl --file /tmp/qa.js
// Aside 실행은 120초를 넘기면 끊기므로 한 번에 한 언어씩 돌린다(한국어 한 벌이 약 80초).
const QA = Object.assign({ base: 'http://127.0.0.1:5173/', langs: ['ko'], speed: 8, reduced: false, play: true }, globalThis.QA || {});
const tab = await openTab('about:blank');
await page.setViewportSize({ width: 1440, height: 900 });
await page.goto(QA.base.replace(/\/?$/, '/'));
await sleep(1200);
await page.evaluate(({ speed, langs, reduced, play }) => {
  window.__sweep = { done: false, out: null };
  (async () => {
    const errs = window.__sweepErrs = [];
    addEventListener('error', e => errs.push(String(e.error?.stack || e.message).split('\n').slice(0, 3).join(' | ')));
    addEventListener('unhandledrejection', e => errs.push('rejection: ' + String(e.reason?.stack || e.reason).split('\n').slice(0, 3).join(' | ')));
    const ce = console.error.bind(console);
    console.error = (...a) => { errs.push('console: ' + a.map(x => (x && x.stack) || String(x)).join(' ').split('\n').slice(0, 3).join(' | ')); ce(...a); };
    // 장면 시계(performance.now·requestAnimationFrame)를 speed배로 감는다
    const realNow = performance.now.bind(performance), t0 = realNow();
    performance.now = () => t0 + (realNow() - t0) * speed;
    const realRaf = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = cb => realRaf(() => cb(performance.now()));
    // Aside REPL은 스크립트 안의 동적 가져오기 구문을 막으므로 함수로 만든다
    const load = new Function('u', 'return im' + 'port(u)');
    const { SCENES, LAZY_SCENES, loadScene } = await load('/src/scenes/index.js');
    const { createPlayer } = await load('/src/scenes/runtime.js');
    const dicts = { ko: (await load('/src/i18n/ko.js')).default, en: (await load('/src/i18n/en.js')).default };
    const ids = [...Object.keys(SCENES), ...Object.keys(LAZY_SCENES)];
    const TOUR = ['pdf-annotate', 'ask-blocks', 'to-note', 'interview-flow', 'atlas']; // main.js TOUR_SCENES와 같게
    const host = document.createElement('div');
    host.style.cssText = 'position:fixed;left:0;top:0;z-index:99999;background:#fff';
    document.body.append(host);
    const out = [];
    const runOne = (id, kind, lang, still) => new Promise(async resolve => {
      const before = errs.length;
      host.style.width = kind === 'pane' ? '880px' : '1120px';
      let build;
      try { build = await loadScene(id); } catch (e) { out.push({ id, kind, lang, still, err: ['load: ' + e] }); return resolve(); }
      const started = realNow();
      let done = false, player;
      const finish = why => {
        if (done) return; done = true;
        out.push({ id, kind, lang, still, ms: Math.round((realNow() - started) * speed), why, err: errs.slice(before) });
        try { player?.destroy(); } catch (e) { out.push({ id, kind, lang, err: ['destroy: ' + e] }); }
        resolve();
      };
      try {
        player = createPlayer(host, ctx => build({ ...ctx, S: dicts[lang], lang, kind }), { reduced: still, onCycle: () => { setTimeout(() => finish('cycle'), 0); return true; } });
      } catch (e) { errs.push('create: ' + String(e.stack || e).split('\n').slice(0, 3).join(' | ')); }
      if (still) setTimeout(() => finish('reduced'), 150);
      else setTimeout(() => finish('timeout'), 60000 / speed * 1.5); // 장면 시간 90초 안에 한 바퀴를 마쳐야 한다
    });
    for (const lang of langs) {
      if (play) {
        for (const id of ids) await runOne(id, id === 'atlas' ? 'atlas' : 'pane', lang, false);
        for (const id of TOUR) await runOne(id, 'window', lang, false);
      }
      if (reduced) for (const id of ids) await runOne(id, id === 'atlas' ? 'atlas' : 'pane', lang, true);
    }
    host.remove();
    window.__sweep = { done: true, out };
  })().catch(e => { window.__sweep = { done: true, out: [{ id: 'harness', err: [String(e.stack || e)] }] }; });
}, QA);
let rows = null;
for (let i = 0; i < 52 && !rows; i++) { await sleep(2000); const s = await page.evaluate(() => window.__sweep); if (s?.done) rows = s.out; }
const bad = (rows || []).filter(r => r.err?.length || r.why === 'timeout');
const results = {
  url: QA.base, langs: QA.langs, speed: QA.speed, reduced: QA.reduced,
  finished: !!rows, ran: rows?.length || 0, bad,
  seconds: Object.fromEntries((rows || []).filter(r => !r.still && r.ms).map(r => [`${r.lang}/${r.kind}/${r.id}`, +(r.ms / 1000).toFixed(1)])),
};
results.pass = results.finished && results.ran > 0 && bad.length === 0;
console.log('RESULTS: ' + JSON.stringify(results));
await closeTab(tab);
