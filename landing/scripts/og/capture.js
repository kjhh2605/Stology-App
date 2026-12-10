// 공유 미리보기 카드 캡처(Aside REPL). 개발 서버의 card.html을 1200×630으로 열어 한국어·영어 카드를 찍고
// 화면 배율 그대로의 JPEG를 "@@IMG og-<lang>.jpg <base64>" 줄로 출력한다. save.mjs가 받아 public/에 저장한다.
// 실행: aside repl --file landing/scripts/og/capture.js > /tmp/og.txt && node landing/scripts/og/save.mjs /tmp/og.txt
// 개발 서버가 5173이 아니면 파일 앞에 globalThis.QA = { base: 'http://127.0.0.1:<port>/' }; 를 붙여 실행한다(landing/qa/와 같은 방식).
const base = ((globalThis.QA || {}).base || 'http://127.0.0.1:5173/').replace(/\/?$/, '/');
await openTab('about:blank');
await page.setViewportSize({ width: 1200, height: 630 });
for (const lang of ['ko', 'en']) {
  await page.goto(base + 'scripts/og/card.html?lang=' + lang);
  let ready = false;
  for (let i = 0; i < 40 && !ready; i++) { ready = await page.evaluate(() => window.__ogReady === true); if (!ready) await sleep(250); }
  if (!ready) { console.log('NOT READY', lang); continue; }
  await sleep(400);
  const buf = await page.screenshot({ type: 'jpeg', quality: 100, clip: { x: 0, y: 0, width: 1200, height: 630 } });
  console.log(`@@IMG og-${lang}.jpg ${Buffer.from(buf).toString('base64')}`);
}
