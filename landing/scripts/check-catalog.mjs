// 정적 검사: 기능 목록·장면·문구가 서로 맞는지 확인한다. 실행: npm run check --prefix landing
// 장면은 브라우저에서 그리는 DOM·캔버스 재현이다. 이 검사는 장면이 '있는지'만 보고, 화면에서 맞게 움직이는지는 보지 않는다.
import { readFileSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..');
const problems = [];
const fail = msg => problems.push(msg);

const { createSearch, normQuery } = await import(resolve(root, 'src/feature-search.js'));
const { ITEMS, CATEGORIES, CATEGORY_COLORS, TOUR_SCENES } = await import(resolve(root, 'src/catalog.js'));
const { SCENES, LAZY_SCENES } = await import(resolve(root, 'src/scenes/index.js'));
const ko = (await import(resolve(root, 'src/i18n/ko.js'))).default;
const en = (await import(resolve(root, 'src/i18n/en.js'))).default;
const shortcutsPath = resolve(root, '..', 'app/docs/keyboard-shortcuts.md');
const sceneExists = id => id in SCENES || id in LAZY_SCENES;

/* ---------- 기능 목록 ---------- */
const EXPECTED = { total: 91, top: 9 };
const ids = ITEMS.map(i => i.id);
if (ids.length !== EXPECTED.total) fail(`기능 수가 ${EXPECTED.total}개가 아닙니다: ${ids.length}`);
if (new Set(ids).size !== ids.length) fail(`id가 중복됩니다: ${ids.filter((id, i) => ids.indexOf(id) !== i).join(', ')}`);
if (ITEMS.filter(i => i.top).length !== EXPECTED.top) fail(`먼저 보이는 기능(top)은 ${EXPECTED.top}개여야 합니다.`);
for (const i of ITEMS) {
  if (!CATEGORIES.includes(i.cat)) fail(`분류 없음: ${i.id} → ${i.cat}`);
  if (i.scene && !sceneExists(i.scene)) fail(`장면 없음: ${i.id} → ${i.scene}`);
  if (i.top && !i.scene) fail(`먼저 보이는 기능은 장면이 있어야 합니다: ${i.id}`);
}
for (const c of CATEGORIES) {
  if (!CATEGORY_COLORS[c]) fail(`분류 색 없음: ${c}`);
  if (!ITEMS.some(i => i.cat === c)) fail(`빈 분류: ${c}`);
}
// 분류 순서대로 놓였는지(보이는 순서가 곧 목록 순서)
const catOrder = ITEMS.map(i => CATEGORIES.indexOf(i.cat));
if (catOrder.some((c, n) => n && c < catOrder[n - 1])) fail('기능이 분류 순서대로 놓이지 않았습니다.');

/* ---------- 단축키: 앱 문서에 있는 표기인지 ---------- */
if (existsSync(shortcutsPath)) {
  const doc = readFileSync(shortcutsPath, 'utf8').replace(/\s+/g, '');
  // 문서 표 밖(입력 규칙·메뉴)에 있는 키는 따로 확인한 근거를 적는다
  const elsewhere = {
    'n-slash': '/ 메뉴 절', 'n-quote': '> + Space 입력 규칙', 'n-headings': '⌘⌥1~3 블록 전환 표', 'n-arrows': '-> 입력 보조 규칙',
    'p-delete': 'PDF 필기 삭제(ui pdf_annotations)', 'p-undo': 'PDF 실행 취소', 'a-send': '⌘Enter 전송(학습도우미 절)',
    'g-search': '⌘K 지도 검색(링크 절)', 'w-zoom': '⌘+ 브라우저 확대', 'n-blocks': '⌘⇧↑ 블록 이동',
  };
  for (const i of ITEMS) {
    if (!i.keys || elsewhere[i.id]) continue;
    const joined = i.keys.join('');
    if (!doc.includes(joined)) fail(`단축키 문서에 없음: ${i.id} (${joined})`);
  }
} else {
  console.warn('참고: app/docs/keyboard-shortcuts.md가 없어 단축키 대조를 건너뜁니다.');
}

/* ---------- 한·영 문구 ---------- */
const shape = (a, b, path = '') => {
  // 언어별 동의어의 개수는 달라도 된다. 아래에서 대상 id와 검색 결과를 검증한다.
  if (path === 'phoneTerms.' || (path.startsWith('searchTerms.') && Array.isArray(a))) return;
  for (const key of Object.keys(a)) {
    if (path === 'scenes.atlas.' || path.startsWith('items.') || path.startsWith('faq.items.')) continue; // 영어 FAQ에는 '영어로 쓸 수 있나요'가 더 있다
    if (!(key in b)) { fail(`[en] 문구 키 없음: ${path}${key}`); continue; }
    const va = a[key], vb = b[key];
    if (Array.isArray(va) !== Array.isArray(vb) || typeof va !== typeof vb) fail(`문구 모양이 다릅니다: ${path}${key}`);
    else if (Array.isArray(va) && path.match(/^(hero\.chapters|features|promises|ai\.providers|ai\.facts|start\.steps|map\.legend)\.?$/) && va.length !== vb.length) fail(`문구 개수가 다릅니다: ${path}${key}`);
    else if (va && typeof va === 'object') shape(va, vb, `${path}${key}.`);
  }
  for (const key of Object.keys(b)) if (!(key in a) && path !== 'scenes.atlas.' && !path.startsWith('faq.items')) fail(`[ko] 문구 키 없음: ${path}${key}`);
};
shape(ko, en);

const PRICE = /₩|\$\s?\d|무료|요금|과금|결제|유료|가격|\bfree\b|\bprice|\bpricing\b|\bpaid\b|\bcost/i;
const text = v => (typeof v === 'string' ? v : typeof v === 'function' ? '' : v && typeof v === 'object' ? Object.values(v).map(text).join(' ') : '');
for (const dict of [ko, en]) {
  const L = `[${dict.lang}]`;
  for (const id of ids) {
    const t = dict.items[id];
    if (!Array.isArray(t) || t.length !== 3 || t.some(s => typeof s !== 'string' || !s.trim())) fail(`${L} 기능 문구(이름·설명·위치) 누락: ${id}`);
  }
  for (const c of CATEGORIES) if (!dict.categories[c]) fail(`${L} 분류 이름 누락: ${c}`);
  // 핵심 기능 탭: 장면이 있어야 하고, 분류가 있어야 한다
  const tabScenes = dict.features.flatMap(f => f.tabs.map(t => t.scene));
  for (const f of dict.features) {
    if (!CATEGORIES.includes(f.cat)) fail(`${L} 핵심 기능 분류 없음: ${f.id}`);
    for (const t of f.tabs) {
      if (!sceneExists(t.scene)) fail(`${L} 핵심 기능 장면 없음: ${f.id} → ${t.scene}`);
      const cat = t.cat || f.cat;
      if (!CATEGORIES.includes(cat)) fail(`${L} 탭 분류 없음: ${t.scene}`);
      if (['pdf-annotate', 'pptx'].includes(t.scene) && cat !== 'pdf') fail(`${L} PDF 기능 연결 오류: ${t.scene}`);
    }
  }
  if (new Set(tabScenes).size !== tabScenes.length) fail(`${L} 핵심 기능 탭 장면이 겹칩니다.`);
  for (const scene of ['blocks', 'note-image', 'note-phone']) {
    if (!dict.features.find(f => f.id === 'write').tabs.some(t => t.scene === scene)) fail(`${L} 필기 탭 누락: ${scene}`);
  }
  const search = createSearch(ITEMS, dict);
  const terms = { ...dict.searchTerms, 'n-image': [...dict.searchTerms['n-image'], ...dict.phoneTerms] };
  for (const [id, words] of Object.entries(terms)) {
    if (!ids.includes(id) || !words.length) fail(`${L} 잘못된 검색 항목: ${id}`);
    for (const word of words) {
      const q = normQuery(word);
      const top = ITEMS.map(it => [it.id, search.rank(it.id, q)]).filter(([, rank]) => rank >= 0).sort((a, b) => a[1] - b[1])[0];
      if (!q || top?.[0] !== id) fail(`${L} 검색 오류: ${word} → ${top?.[0]} (기대: ${id})`);
    }
  }
  if (dict.phoneTerms.some(term => !search.wantsPhone(term)) || ['사진', 'photos', '⌘C'].some(q => search.wantsPhone(q))) fail(`${L} 사진 미리보기 선택 오류`);
  // 첫 화면 여섯 장
  const chapters = dict.hero.chapters.map(c => c.id);
  if (chapters.join() !== Object.keys(TOUR_SCENES).join() || chapters.some(id => !sceneExists(TOUR_SCENES[id]))) fail(`${L} 첫 화면 장 순서: ${chapters.join()}`);
  // 가격·무료 표현 금지(페이지 문구 전체)
  const { scenes, ...page } = dict;
  if (PRICE.test(text(page))) fail(`${L} 가격·무료 표현이 있습니다: ${text(page).match(PRICE)[0]}`);
  // 지원하지 않는 도구 이름
  if (/Notion|GoodNotes|Notability|Obsidian|Gemini|Antigravity|OpenAI API(?! ?(키|key))/i.test(text(page))) fail(`${L} 지원하지 않는 도구 이름이 있습니다.`);
  // 음성 입력은 API 키가 필요하다고 밝힌다
  if (!/API (키|key)/i.test(text(dict.features))) fail(`${L} 음성 입력의 API 키 안내가 없습니다.`);
}

/* ---------- 지식지도 장면: 영어 번역과 검색 결과 ---------- */
const { ATLAS } = await import(resolve(root, 'src/scenes/atlas-data.js'));
const { ATLAS_TOUR } = await import(resolve(root, 'src/scenes/atlas-loop.js'));
const atlasIndex = name => ATLAS.concepts.findIndex(c => c.name === name);
for (const [key, name] of Object.entries(ATLAS_TOUR)) if (atlasIndex(name) < 0) fail(`지도 장면 개념 없음: ${key} ${name}`);
const tourTexts = new Set();
for (const name of Object.values(ATLAS_TOUR)) {
  const i = atlasIndex(name), c = ATLAS.concepts[i];
  if (!c) continue;
  tourTexts.add(c.def);
  c.places.forEach(p => tourTexts.add(p[3]));
  ATLAS.links.filter(l => l.s === i || l.o === i).forEach(l => { if (l.cond) tourTexts.add(l.cond); if (l.reason) tourTexts.add(l.reason); });
}
const E = en.scenes.atlas || {};
for (const c of ATLAS.concepts) if (!E.names?.[c.name]) fail(`[en] 지도 개념 이름 번역 누락: ${c.name}`);
for (const u of ATLAS.units) if (!E.units?.[u]) fail(`[en] 지도 단원 번역 누락: ${u}`);
for (const s of ATLAS.sources) if (!E.sources?.[s.title]) fail(`[en] 지도 자료 이름 번역 누락: ${s.title}`);
for (const t of tourTexts) if (!E.text?.[t]) fail(`[en] 지도 장면 문구 번역 누락: ${t}`);
// graph_controls.rs와 같은 규칙: 공백을 빼고 소문자로 비교, 이름이 검색어와 같은 개념이 먼저, 나머지는 이름순
const squash = v => String(v).replace(/\s/g, '').toLowerCase();
for (const dict of [ko, en]) {
  const query = dict.scenes.atlas?.query;
  if (!query) { fail(`[${dict.lang}] scenes.atlas.query 누락`); continue; }
  const nameOf = c => (dict.scenes.atlas.names?.[c.name] || c.name);
  const hits = ATLAS.concepts.filter(c => squash(nameOf(c)).includes(squash(query)));
  hits.sort((a, b) => (squash(nameOf(a)) === squash(query) ? 0 : 1) - (squash(nameOf(b)) === squash(query) ? 0 : 1) || (squash(nameOf(a)) < squash(nameOf(b)) ? -1 : 1));
  if (hits[0]?.name !== ATLAS_TOUR.question) fail(`[${dict.lang}] 지도 검색어 '${query}'의 첫 결과가 ${ATLAS_TOUR.question}가 아닙니다: ${hits[0]?.name}`);
}

/* ---------- 버전: config.js 한 곳에서만 ---------- */
const version = readFileSync(resolve(root, 'src/config.js'), 'utf8').match(/DOWNLOAD_VERSION = '([^']+)'/)?.[1];
if (!version) fail('src/config.js에서 DOWNLOAD_VERSION을 찾지 못했습니다.');
for (const dict of [ko, en]) {
  const text = JSON.stringify(dict);
  // 0.2.2 같은 버전 꼴(앞자리 1~2자리). 2026.12.10 같은 날짜는 잡지 않는다
  const hit = text.match(/.{0,30}(?<![\d.])\d{1,2}\.\d{1,3}\.\d{1,3}(?![\d.]).{0,10}/);
  if (hit) fail(`[${dict.lang}] 문구에 버전 번호를 직접 적었습니다. {version}을 쓰세요: ${hit[0]}`);
  if (!dict.hero.req.some(r => r.includes('{version}'))) fail(`[${dict.lang}] hero.req에 {version}이 없습니다.`);
}
for (const f of ['index.html', 'en/index.html']) {
  const html = readFileSync(resolve(root, f), 'utf8');
  if (!html.includes('"softwareVersion":"%DOWNLOAD_VERSION%"')) fail(`${f}: JSON-LD softwareVersion은 %DOWNLOAD_VERSION%이어야 합니다(빌드할 때 채운다).`);
}

/* ---------- 정적 파일 ---------- */
for (const f of ['public/mark.png', 'public/og-ko.jpg', 'public/og-en.jpg', 'public/updates/appcast.xml', 'public/fonts/SUIT-Variable.woff2']) {
  if (!existsSync(resolve(root, f))) fail(`파일 없음: ${f}`);
}
for (const p of ko.ai.providers) {
  const file = ['public/media/providers/' + p.id + '.svg', 'public/media/providers/' + p.id + '.png'].find(f => existsSync(resolve(root, f)));
  if (!file) fail(`공급자 아이콘 없음: ${p.id}`);
}

if (problems.length) { console.error('검사 실패:\n- ' + problems.join('\n- ')); process.exit(1); }
const sceneCount = new Set(ITEMS.filter(i => i.scene).map(i => i.scene)).size;
console.log(`검사 통과: 기능 ${ITEMS.length}개(장면 있는 기능 ${ITEMS.filter(i => i.scene).length}개, 장면 ${sceneCount}종) · 분류 ${CATEGORIES.length} · 지도 개념 ${ATLAS.concepts.length} · 한/영 문구 일치`);
