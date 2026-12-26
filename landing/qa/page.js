// 랜딩 페이지 동작 확인(Aside REPL). 한 언어·한 화면 크기로 페이지를 열어 아래를 확인하고 RESULTS: JSON을 출력한다.
// - 가로 넘침이 없고, 첫 화면에 제목과 다운로드 단추가 보인다
// - 첫 화면 투어: 여섯 탭을 누르면 선택·캡션이 바뀌고 앱 창(지식지도는 캔버스)이 그려진다
// - 핵심 기능 01–05: 두 번째 탭을 누르면 장면과 설명이 바뀐다. 06 지식지도 캔버스가 그려진다
// - 모든 기능: 처음에는 핵심 항목만 보인다, 검색 순위(이름 일치가 먼저, 수식키 순서·cmd 같은 낱말), 분류 필터 개수,
//   없는 검색어의 빈 안내, Esc로 지우면 원래 순서, 접을 때 단추가 누른 자리에 남는다
// - 미리보기: 열면 장면이 그려진다, → 키가 목록 순서대로 넘어간다, (641px 이상) 창 안 스크롤 없이 들어간다, Esc로 닫으면 포커스가 돌아온다
// - 장면은 보여 주기만 한다: 모든 장면이 inert이고, Tab이 장면 속 재현 단추로 들어가지 않는다
// - 언어 링크가 다른 언어 페이지로 가며 해시를 유지한다, FAQ가 열린다, 데이터 안내 대화상자가 열린다, 오류가 없다
// 증명하지 않는 것: 장면 그림이 앱과 같은지·글이 잘리지 않는지(shots로 찍어 눈으로 볼 것), 모든 장면의 실행(scenes.js),
// 실제 Mac 앱 동작, 배포 환경(VITE_SITE_URL·분석 스크립트), 실제 터치 기기.
// 실행(개발 서버가 떠 있어야 한다): aside repl --file landing/qa/page.js
// 설정은 파일 앞에 globalThis.QA = { base, lang: 'ko'|'en', width, height, reduced, shots } 를 붙여 바꾼다.
//   예: (echo "globalThis.QA={lang:'en',width:390,height:844,reduced:true,shots:true};"; cat landing/qa/page.js) > /tmp/qa.js
//       aside repl --file /tmp/qa.js > /tmp/qa.txt && node landing/qa/save-shots.mjs /tmp/qa.txt
// shots가 true면 구간마다 화면을 "@@IMG <이름>.jpg <base64>" 줄로 내보낸다.
// 동적으로 받는 장면은 탭 전환이 끝나고 새 프레임이 붙었는지 확인한다.
const QA = Object.assign({ base: 'http://127.0.0.1:5173/', lang: 'ko', width: 1440, height: 900, reduced: false, shots: false }, globalThis.QA || {});
const url = QA.base.replace(/\/?$/, '/') + (QA.lang === 'en' ? 'en/' : '');
// 검색어 → 맨 앞에 와야 하는 기능 id(정규식이면 그 꼴)
const SEARCH = {
  ko: [['마크다운', 'n-markdown'], ['QR', 'n-image'], ['휴대폰', 'n-image'], ['사진', 'n-image'], ['이미지 드래그', 'n-image'], ['⌘C', 'n-image'], ['그룹화', 'n-diagram'], ['표', 'n-table'], ['⌘L', 'a-blocks'], ['cmd+l', 'a-blocks'], ['⇧⌘D', 'n-diagram'], ['shift cmd d', 'n-diagram'], ['내보내기', 'n-export'], ['면접', /^i-/], ['음성', 'a-voice']],
  en: [['phone', 'n-image'], ['photo', 'n-image'], ['cmd+c', 'n-image'], ['group', 'n-diagram'], ['table', 'n-table'], ['voice', 'a-voice'], ['cmd l', 'a-blocks'], ['shift cmd d', 'n-diagram'], ['export', 'n-export'], ['new note', 'n-new'], ['interview', /^i-/]],
}[QA.lang];
const results = [];
const check = (label, pass, detail) => results.push(detail === undefined ? { label, pass: !!pass } : { label, pass: !!pass, detail });
const ev = (fn, arg) => page.evaluate(fn, arg);
const shot = async name => {
  if (!QA.shots) return;
  const b = await page.screenshot({ type: 'jpeg', quality: 72 });
  console.log(`@@IMG ${QA.lang}-${QA.width}x${QA.height}${QA.reduced ? '-reduced' : ''}-${name}.jpg ${Buffer.from(b).toString('base64')}`);
};
const scrollTo = (sel, off = 0) => ev(([s, o]) => { const el = document.querySelector(s); window.scrollTo({ top: el.getBoundingClientRect().top + scrollY - o, behavior: 'instant' }); }, [sel, off]);
const visible = () => ev(() => [...document.querySelectorAll('.index-grid .fi-card')].filter(c => c.offsetParent).map(c => c.dataset.id));

const tab = await openTab('about:blank');
await page.setViewportSize({ width: QA.width, height: QA.height });
if (QA.reduced) await page.emulateMedia({ reducedMotion: 'reduce' });
await page.goto(url);
await ev(() => {
  window.__errs = [];
  addEventListener('error', e => window.__errs.push(String(e.message)));
  addEventListener('unhandledrejection', e => window.__errs.push('rejection: ' + String(e.reason)));
  const ce = console.error.bind(console);
  console.error = (...a) => { window.__errs.push('console: ' + a.map(String).join(' ')); ce(...a); };
});
await sleep(1600);
if (QA.reduced) check('동작 줄이기 흉내가 적용됨', await ev(() => matchMedia('(prefers-reduced-motion: reduce)').matches));

/* 첫 화면 */
const first = await ev(() => {
  const r = s => document.querySelector(s).getBoundingClientRect();
  return { overflow: document.documentElement.scrollWidth - innerWidth, h1: Math.round(r('#hero-title').bottom), cta: Math.round(r('.hero-actions .cta-primary').bottom), tourTop: Math.round(r('.tour-screen').top), vh: innerHeight, lang: document.documentElement.lang };
});
check('문서 언어', first.lang === QA.lang, first.lang);
check('가로 넘침 없음', first.overflow <= 1, first.overflow);
check('첫 화면에 제목과 다운로드 단추', first.h1 < first.vh && first.cta < first.vh, first);
await shot('01-hero');

/* 첫 화면 투어 */
const tourTabs = await ev(() => [...document.querySelectorAll('.tour-tab')].map(t => t.textContent.trim()));
check('투어 탭 여섯 개', tourTabs.length === 6, tourTabs);
await scrollTo('.tour', 80);
for (let i = 1; i < tourTabs.length; i++) {
  // 좁은 화면에서 다음 탭이 재생 단추 밑으로 잘려 있으면 먼저 가로로 넘긴다.
  await ev(n => {
    const tab = document.querySelector(`#tour-tab-${n}`);
    const r = tab.getBoundingClientRect(), strip = tab.parentElement.getBoundingClientRect();
    if (r.left < strip.left || r.right > strip.right) tab.scrollIntoView({ block: 'nearest', inline: 'center', behavior: 'instant' });
  }, i);
  await page.click(`#tour-tab-${i}`);
  await page.waitForSelector(`#tour-panel[aria-labelledby="tour-tab-${i}"]:not(.switching) .app-frame-wrap`, { timeout: 8000 });
  const st = await ev(n => ({
    selected: document.querySelector(`#tour-tab-${n}`).getAttribute('aria-selected'),
    caption: document.querySelector('.tour-caption strong')?.textContent || '',
    frame: !!document.querySelector('.tour-host .app-frame-wrap'),
    canvas: [...document.querySelectorAll('.tour-host canvas')].some(c => c.width > 0 && c.getBoundingClientRect().width > 0),
  }), i);
  check(`투어 '${tourTabs[i]}' 선택`, st.selected === 'true' && tourTabs[i].includes(st.caption) && st.caption && st.frame && (i !== tourTabs.length - 1 || st.canvas), st);
  if (i === 1 || i === 5) await shot(`02-tour-${i}`);
}

/* 핵심 기능 01–05 */
const featureIds = await ev(() => [...document.querySelectorAll('#features > section')].map(s => s.id));
for (const id of featureIds) {
  await scrollTo(`#${id}`, 0);
  await sleep(900);
  const before = await ev(s => document.querySelector(`#${s} .feature-detail`).textContent, id);
  await page.click(`#${id}-tab-1`);
  await page.waitForSelector(`#${id}-stage[aria-labelledby="${id}-tab-1"]:not(.switching) .app-frame-wrap`, { timeout: 8000 });
  const st = await ev(s => ({ selected: document.querySelector(`#${s}-tab-1`).getAttribute('aria-selected'), frame: !!document.querySelector(`#${s} .stage-host .app-frame-wrap`), detail: document.querySelector(`#${s} .feature-detail`).textContent }), id);
  check(`기능 ${id} 두 번째 탭`, st.selected === 'true' && st.frame && st.detail && st.detail !== before, { selected: st.selected, frame: st.frame });
  if (id === featureIds[0]) {
    // 재생 단추가 숨겨지는 동작 줄이기 모드에서는 다음 섹션의 첫 탭으로 이동한다.
    await ev(s => document.querySelector(`#${s} .feature-more`).focus(), id);
    await page.keyboard.press('Tab');
    const f = await ev(() => ({
      inScene: !!document.activeElement?.closest('.app-frame-wrap'),
      motion: document.activeElement === document.querySelector('#write .stage-motion'),
      nextSection: document.activeElement === document.querySelector('#ask .ftab[aria-selected=true]'),
    }));
    check('Tab이 장면 안으로 들어가지 않음', !f.inScene && (QA.reduced ? f.nextSection : f.motion), f);
    for (const [n, cat] of [[4, 'pdf'], [5, 'pdf'], [2, 'notes']]) {
      await page.click(`#write-tab-${n}`);
      await page.waitForSelector(`#write-stage[aria-labelledby="write-tab-${n}"]:not(.switching) .app-frame-wrap`, { timeout: 8000 });
      await page.click('#write .feature-more');
      const result = await ev(() => ({
        category: document.querySelector('.cat-pill[aria-pressed="true"]').dataset.cat,
        total: +document.querySelector('.cat-pill[aria-pressed="true"] small').textContent,
      }));
      const shown = await visible();
      check(`필기 탭 ${n} 기능 목록 연결`, result.category === cat && shown.length === result.total && shown.every(id => id.startsWith(cat === 'pdf' ? 'p-' : 'n-')), result);
      await page.click('.cat-pill[data-cat=""]');
      await scrollTo('#write .feature-body', 80);
    }
  }
  await shot(`03-feature-${id}`);
}
await scrollTo('#map', 0);
await sleep(2200);
const mapCanvas = await ev(() => [...document.querySelectorAll('#map canvas')].map(c => [c.width, c.height, Math.round(c.getBoundingClientRect().width)]));
check('06 지식지도 캔버스', mapCanvas.some(([w, h, cw]) => w > 0 && h > 0 && cw > 0), mapCanvas);
await shot('04-map');
await scrollTo('#ai', 0);
await sleep(700);
await shot('05-ai');

/* 모든 기능 */
await scrollTo('#all', 0);
await sleep(700);
const total = await ev(() => document.querySelectorAll('.index-grid .fi-card').length);
const order0 = await visible();
check('처음에는 핵심 항목만', order0.length > 0 && order0.length < total, { shown: order0.length, total });
await shot('06-index');
for (const [q, want] of SEARCH) {
  await page.fill('.index-search input', q);
  await sleep(350);
  const v = await visible();
  check(`검색 '${q}' 첫 결과`, v.length > 0 && (want instanceof RegExp ? want.test(v[0]) : v[0] === want), v.slice(0, 4));
}
await page.fill('.index-search input', 'QR');
await page.click('.fi-open[data-id="n-image"]');
await page.waitForSelector('#preview-dialog .ph-screen', { state: 'attached', timeout: 8000 });
check('QR 검색 후 휴대폰 미리보기', await ev(() => document.querySelector('#preview-dialog [data-photo="note-phone"]').getAttribute('aria-pressed') === 'true'));
await page.click('#preview-dialog [data-photo="note-image"]');
await page.waitForSelector('#preview-dialog .ph-row', { state: 'attached', timeout: 8000 });
check('이미지 배치로 전환', await ev(() => document.querySelector('#preview-dialog [data-photo="note-image"]').getAttribute('aria-pressed') === 'true'));
await page.keyboard.press('Escape');
await page.fill('.index-search input', QA.lang === 'ko' ? '사진' : 'photos');
await page.click('.fi-open[data-id="n-image"]');
await page.waitForSelector('#preview-dialog .ph-row', { state: 'attached', timeout: 8000 });
check('일반 사진 검색은 이미지 배치부터', await ev(() => document.querySelector('#preview-dialog [data-photo="note-image"]').getAttribute('aria-pressed') === 'true'));
await page.keyboard.press('Escape');
await page.fill('.index-search input', 'zzqxv');
await sleep(350);
const empty = await ev(() => ({ shown: [...document.querySelectorAll('.index-grid .fi-card')].filter(c => c.offsetParent).length, note: !document.querySelector('.index-empty').hidden }));
check('없는 검색어는 빈 안내', empty.shown === 0 && empty.note, empty);
await page.press('.index-search input', 'Escape');
await sleep(350);
check('Esc로 지우면 원래 순서', JSON.stringify(await visible()) === JSON.stringify(order0));
const counts = await ev(() => Object.fromEntries([...document.querySelectorAll('.cat-pill[data-cat]')].filter(p => p.dataset.cat).map(p => [p.dataset.cat, +p.querySelector('small').textContent])));
for (const cat of ['interview', 'notes']) {
  await page.click(`.cat-pill[data-cat="${cat}"]`);
  const n = (await visible()).length;
  check(`분류 '${cat}' 개수`, n === counts[cat], { shown: n, badge: counts[cat] });
}
await page.click('.cat-pill[data-cat=""]');
check('전체로 돌아오면 다시 접힘', (await visible()).length === order0.length);
await page.click('.index-more');
check('모두 펼치기', (await visible()).length === total);
await ev(() => { const b = document.querySelector('.index-more'); window.scrollTo({ top: b.getBoundingClientRect().top + scrollY - innerHeight + 160, behavior: 'instant' }); });
await sleep(400);
const btnBefore = await ev(() => Math.round(document.querySelector('.index-more').getBoundingClientRect().top));
await ev(() => document.querySelector('.index-more').click()); // 스크롤 없이 그 자리에서 누른다
await sleep(700);
const btnAfter = await ev(() => Math.round(document.querySelector('.index-more').getBoundingClientRect().top));
check('접어도 단추가 제자리', Math.abs(btnAfter - btnBefore) <= 2 && (await visible()).length === order0.length, { before: btnBefore, after: btnAfter });

/* 미리보기 */
const sceneOrder = await ev(() => [...document.querySelectorAll('.index-grid .fi-card')].filter(c => c.offsetParent && c.querySelector('.fi-open')).map(c => c.dataset.id));
const firstId = sceneOrder[0];
await scrollTo(`.fi-card[data-id="${firstId}"]`, 200);
await page.click(`.fi-open[data-id="${firstId}"]`);
const pv = await ev(id => {
  const d = document.querySelector('#preview-dialog');
  return { open: d.open, title: document.querySelector('#pv-title').textContent, name: document.querySelector(`.fi-card[data-id="${id}"] h3`).textContent.trim(), frame: !!d.querySelector('.pv-host .app-frame-wrap'), scrolls: d.scrollHeight - d.clientHeight, vw: innerWidth };
}, firstId);
check('미리보기 열림', pv.open && pv.title === pv.name && pv.frame, pv);
if (pv.vw >= 641) check('미리보기가 창 안에 들어감', pv.scrolls <= 1, pv.scrolls);
await shot('07-preview');
await page.keyboard.press('ArrowRight');
await sleep(1100);
const nextTitle = await ev(() => document.querySelector('#pv-title').textContent);
const wantNext = await ev(id => document.querySelector(`.fi-card[data-id="${id}"] h3`).textContent.trim(), sceneOrder[1]);
check('→ 키는 목록 순서대로', nextTitle === wantNext, { got: nextTitle, want: wantNext });
await page.keyboard.press('Escape');
await sleep(500);
const back = await ev(id => ({ open: document.querySelector('#preview-dialog').open, focus: document.activeElement?.dataset?.id || document.activeElement?.tagName }), sceneOrder[1]);
check('Esc로 닫고 포커스 복귀', !back.open && back.focus === sceneOrder[1], back);

/* 시작하기 · FAQ · 마무리 */
await scrollTo('#start', 0);
await sleep(600);
await shot('08-start');
await scrollTo('#faq', 0);
await sleep(500);
await page.click('.faq-list details:first-child summary');
check('FAQ 열기', await ev(() => document.querySelector('.faq-list details').open));
await shot('09-faq');
await page.click('#faq-transfer summary');
await page.click('#faq-transfer [data-open-info]');
check('FAQ에서 휴대폰 안내까지 열림', await ev(() => document.querySelector('#data-dialog').open && /휴대폰|Phone photos/.test(document.querySelector('#data-dialog').textContent)));
await page.keyboard.press('Escape');
await ev(() => window.scrollTo({ top: document.documentElement.scrollHeight, behavior: 'instant' }));
await sleep(700);
await shot('10-closing');
await page.click('.footer-links [data-open-info]');
check('데이터 안내 대화상자', await ev(() => document.querySelector('#data-dialog').open));
await page.keyboard.press('Escape');
await sleep(300);

/* 언어 링크: 누를 때 현재 해시를 붙인다(이동은 막고 주소만 본다) */
const langHref = await ev(() => {
  history.replaceState(null, '', '#faq');
  const stop = e => e.preventDefault();
  addEventListener('click', stop, true);
  const a = document.querySelector('[data-lang-link]');
  a.click();
  removeEventListener('click', stop, true);
  return new URL(a.href).pathname + new URL(a.href).hash;
});
check('언어 링크가 해시를 유지', langHref === (QA.lang === 'en' ? '/#faq' : '/en/#faq'), langHref);

check('모든 장면이 inert', await ev(() => { const w = [...document.querySelectorAll('.app-frame-wrap')]; return w.length > 0 && w.every(x => x.inert); }));
const errs = await ev(() => window.__errs);
const logs = ((await page.console.logs()) || []).filter(l => /error/i.test(l.type || l.level || '')).map(l => String(l.text || l.message || JSON.stringify(l)).slice(0, 200));
check('오류 없음', errs.length === 0 && logs.length === 0, { errs, logs });
const failed = results.filter(r => !r.pass);
console.log('RESULTS: ' + JSON.stringify({ url, lang: QA.lang, viewport: [QA.width, QA.height], reduced: QA.reduced, pass: failed.length === 0, failed: failed.length, results }));
await closeTab(tab);
