// 랜딩 페이지. 첫 화면(여섯 장면 투어) → 세 가지 약속 → 핵심 기능 01–05 → 06 지식지도 → AI 연결 → 모든 기능 → 시작하기 → FAQ.
// 문구는 i18n/{ko,en}.js, 기능 목록은 catalog.js, 앱 화면 재현은 scenes/에 있다.
import './style.css';
import './sections.css';
import './app-ui.css';
import { createSearch, normQuery } from './feature-search.js';
import { ITEMS, CATEGORIES, CATEGORY_COLORS, TOUR_SCENES } from './catalog.js';
import { createPlayer, prefersReduced } from './scenes/runtime.js';
import { loadScene } from './scenes/index.js';
import { initAnalytics, bindTracking, track } from './analytics.js';
import { DOWNLOAD_URL, DOWNLOAD_VERSION, RELEASES_URL, DISCORD_URL } from './config.js';

const lang = document.documentElement.lang === 'en' ? 'en' : 'ko';
// 문구의 {version}은 배포 설정의 버전으로 채운다. 버전은 config.js의 DOWNLOAD_VERSION 한 곳에서만 바꾼다
const withVersion = v => typeof v === 'string' ? v.replaceAll('{version}', DOWNLOAD_VERSION)
  : Array.isArray(v) ? v.map(withVersion)
  : v && typeof v === 'object' ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, withVersion(x)])) : v;
// 각 HTML이 해당 언어 모듈을 미리 요청하므로 다른 언어의 문구는 내려받지 않는다.
const { default: copy } = await (lang === 'en' ? import('./i18n/en.js') : import('./i18n/ko.js'));
const S = withVersion(copy);
initAnalytics();

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];
const esc = v => String(v ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

/* ---------- 아이콘 ---------- */
const svg = (body, { fill = false, w = 1.7 } = {}) => `<svg viewBox="0 0 24 24" ${fill ? 'fill="currentColor"' : `fill="none" stroke="currentColor" stroke-width="${w}" stroke-linecap="round" stroke-linejoin="round"`} aria-hidden="true">${body}</svg>`;
const I = {
  download: svg('<path d="M12 4v11M7 10.5l5 5 5-5M5 20h14"/>', { w: 1.9 }),
  arrow: svg('<path d="M5 12h14M13 6l6 6-6 6"/>', { w: 1.9 }),
  play: svg('<path d="M8 5.5v13l10.5-6.5z"/>', { fill: true }),
  pause: svg('<path d="M7 5h3.2v14H7zM13.8 5H17v14h-3.2z"/>', { fill: true }),
  close: svg('<path d="M6 6l12 12M18 6 6 18"/>', { w: 2 }),
  search: svg('<circle cx="11" cy="11" r="6.5"/><path d="m20 20-4.2-4.2"/>', { w: 1.9 }),
  prev: svg('<path d="M15 6l-6 6 6 6"/>', { w: 2 }),
  next: svg('<path d="M9 6l6 6-6 6"/>', { w: 2 }),
  discord: '<svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M19.6 5.6A17 17 0 0 0 15.4 4l-.5 1a15.7 15.7 0 0 0-5.8 0l-.5-1a17 17 0 0 0-4.2 1.6C1.7 9.6 1 13.5 1.3 17.3A17.3 17.3 0 0 0 6.5 20l1.1-1.7c-.6-.2-1.2-.5-1.7-.8l.4-.3a12.3 12.3 0 0 0 11.4 0l.4.3c-.5.3-1.1.6-1.7.8l1.1 1.7a17.2 17.2 0 0 0 5.2-2.7c.4-4.4-.7-8.3-3.1-11.7zM8.7 15c-1 0-1.9-1-1.9-2.1s.8-2.2 1.9-2.2 1.9 1 1.9 2.2S9.8 15 8.7 15zm6.6 0c-1 0-1.9-1-1.9-2.1s.8-2.2 1.9-2.2 1.9 1 1.9 2.2-.8 2.1-1.9 2.1z"/></svg>',
  // 첫 화면 여섯 장
  write: svg('<path d="M4.5 19.5h4l10-10a2.1 2.1 0 0 0-3-3l-10 10z"/><path d="m14 8 2.5 2.5"/>'),
  phone: svg('<rect x="5" y="2" width="14" height="20" rx="3"/><path d="M10 18.5h4"/><circle cx="12" cy="10" r="3.5"/>'),
  ask: svg('<path d="M5 5.5h14a1 1 0 0 1 1 1V15a1 1 0 0 1-1 1H10l-4.5 3.5V16H5a1 1 0 0 1-1-1V6.5a1 1 0 0 1 1-1z"/><path d="M8.5 10.5h7"/>'),
  organize: svg('<path d="M7 3.5h7l4 4V20a.5.5 0 0 1-.5.5h-10A.5.5 0 0 1 7 20z"/><path d="M14 3.5V8h4M10 12.5h5M10 16h3.5"/><path d="M3.8 9.2l.6 1.6 1.6.6-1.6.6-.6 1.6-.6-1.6-1.6-.6 1.6-.6z" fill="currentColor" stroke="none"/>'),
  interview: svg('<rect x="9" y="3.5" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v2.5"/>'),
  map: svg('<circle cx="6" cy="7" r="2.2"/><circle cx="18" cy="6.5" r="2.2"/><circle cx="12.5" cy="17.5" r="2.6"/><path d="M7.2 9 11 15M16.9 8.6 13.7 15M8.2 6.8l7.6-.3" stroke-dasharray="1.4 2.4"/>'),
  // 약속
  account: svg('<circle cx="10" cy="8" r="3.6"/><path d="M3.5 20a6.5 6.5 0 0 1 11.4-4.3M15.5 18.5l2 2 3.5-4"/>'),
  mac: svg('<rect x="4" y="5" width="16" height="11" rx="1.5"/><path d="M2.5 19.5h19"/>'),
  offline: svg('<path d="M7 3.5h7l4 4V20a.5.5 0 0 1-.5.5h-10A.5.5 0 0 1 7 20z"/><path d="M14 3.5V8h4M9.8 14.2l1.8 1.8 3.4-3.6"/>'),
  // AI 사실
  key: svg('<circle cx="8" cy="15.5" r="4"/><path d="m11 12.5 8-8M16 7.5l2.3 2.3M13.7 9.8l1.8 1.8"/>'),
  gauge: svg('<path d="M3.8 16.5a8.2 8.2 0 1 1 16.4 0"/><path d="m12 16.5 4.2-5"/>'),
  send: svg('<path d="M4.5 11.5 20 4.5l-6.5 15.5-2.7-6.3z"/><path d="m10.8 13.7 4.4-4.4"/>'),
};
const PROVIDER_ICON = { claude: 'claude.svg', codex: 'codex.svg' };

/* ---------- 조각 ---------- */
const downloadLink = (place, cls = 'cta cta-primary', label = S.hero.cta) => !__DOWNLOAD_AVAILABLE__
  ? `<span class="${cls}" aria-disabled="true">${esc(S.pendingDownload)}</span>`
  : `<a class="${cls}" href="${DOWNLOAD_URL}" data-track="download_click:${place}">${I.download}<span>${esc(label)}</span></a>`;
const discordLink = (label, place, cls = 'text-link') => `<a class="${cls}" href="${DISCORD_URL}" target="_blank" rel="noopener" aria-label="${esc(S.discordUrlLabel)}" data-track="outbound:discord-${place}">${I.discord}<span>${esc(label)}</span></a>`;
const kicker = (num, label) => `<p class="kicker">${num ? `<span class="num">${num}</span>` : ''}${esc(label)}</p>`;
const keycaps = keys => keys.map(k => `<kbd>${esc(k)}</kbd>`).join('');
const LANGS = [{ code: 'ko', label: 'KO', path: '/' }, { code: 'en', label: 'EN', path: '/en/' }];
const motionButton = cls => `<button type="button" class="motion-btn ${cls}" aria-label="${esc(S.featureUi.pause)}">${I.pause}</button>`;

const H = S.hero;
const photoTabs = S.features.find(f => f.id === 'write').tabs.filter(t => t.scene === 'note-image' || t.scene === 'note-phone');
const moreLabel = cat => ({ notes: S.featureUi.moreNotes, pdf: S.featureUi.morePdf })[cat] || S.featureUi.more;
const featureSection = (f, i) => `
<section id="${f.id}" class="section feature${i % 2 ? ' alt' : ''}" aria-labelledby="${f.id}-title">
  <div class="container">
    <div class="section-head reveal">${kicker(f.num, f.label)}<h2 class="section-title" id="${f.id}-title">${esc(f.title)}</h2><p class="lead">${esc(f.lead)}</p></div>
    <div class="feature-body${i % 2 ? ' flip' : ''}">
      <div class="ftabs-col">
        <div class="ftabs" role="tablist" aria-label="${esc(f.label)}">
          ${f.tabs.map((t, n) => `<button type="button" class="ftab" role="tab" id="${f.id}-tab-${n}" aria-controls="${f.id}-stage" aria-selected="${n === 0}" tabindex="${n === 0 ? 0 : -1}"><span class="fp"><i></i></span><span class="ft">${esc(t.t)}</span><span class="fd"><span>${t.d}</span></span></button>`).join('')}
        </div>
        <a class="feature-more text-link" href="#all" data-cat="${f.cat}"><span>${esc(moreLabel(f.cat))}</span> ${I.arrow}</a>
      </div>
      <div class="stage-col reveal">
        <div class="stage" id="${f.id}-stage" role="tabpanel" aria-labelledby="${f.id}-tab-0"><div class="stage-host"></div></div>
        <p class="feature-detail">${f.tabs[0].d}</p>
        <div class="stage-foot"><p class="stage-note">${esc(f.tabs[0].note || f.note)}</p>${motionButton('stage-motion')}</div>
      </div>
    </div>
  </div>
</section>`;

const card = it => {
  const [name, desc, where] = S.items[it.id];
  const color = CATEGORY_COLORS[it.cat];
  return `<article class="fi-card${it.top ? '' : ' extra'}${it.scene ? '' : ' static'}" data-id="${it.id}" style="--c:${color}">
    <p class="fc"><i></i>${esc(S.categories[it.cat])}${it.scene ? `<span class="play">${I.play}${esc(S.index.play)}</span>` : ''}</p>
    <h3>${it.scene ? `<button type="button" class="fi-open" data-id="${it.id}">${esc(name)}</button>` : esc(name)}</h3>
    <p class="fdesc">${esc(desc)}</p>
    <p class="fi-foot">${it.keys ? `<span class="fk">${keycaps(it.keys)}</span>` : ''}<span class="fw">${esc(where)}</span></p>
  </article>`;
};
const counts = Object.fromEntries(CATEGORIES.map(c => [c, ITEMS.filter(i => i.cat === c).length]));

document.querySelector('#app').innerHTML = `
<a class="skip-link" href="#main">${esc(S.nav.skip)}</a>
<header class="site-header"><div class="container header-inner">
  <a class="brand" href="${S.path}" aria-label="${esc(S.nav.brandAria)}"><img src="/mark.png" alt="" width="28" height="28"><span>Stology</span></a>
  <nav class="site-nav" aria-label="${esc(S.nav.menuAria)}">
    <a href="#features">${esc(S.nav.features)}</a><a href="#map">${esc(S.nav.map)}</a><a href="#ai">${esc(S.nav.ai)}</a><a href="#all">${esc(S.nav.all)}</a><a href="#start">${esc(S.nav.start)}</a><a href="#faq">${esc(S.nav.faq)}</a>
  </nav>
  <div class="header-right">
    <div class="lang-toggle" role="group" aria-label="${esc(S.nav.langAria)}">${LANGS.map(l => l.code === lang ? `<span lang="${l.code}" aria-current="true">${l.label}</span>` : `<a href="${l.path}" hreflang="${l.code}" lang="${l.code}" aria-label="${esc(S.other.aria)}" data-lang-link>${l.label}</a>`).join('')}</div>
    ${downloadLink('header', 'cta cta-primary cta-sm', S.nav.download)}
  </div>
</div></header>

<main id="main">
<section class="hero" aria-labelledby="hero-title">
  <div class="container hero-copy">
    <p class="hero-eyebrow"><b>${esc(H.eyebrowTag)}</b>${esc(H.eyebrow)}</p>
    <h1 id="hero-title">${H.title.map(l => `<span class="line">${l}</span>`).join('')}</h1>
    <p class="hero-lead">${esc(H.lead)}</p>
    <div class="hero-actions">${downloadLink('hero')}<a class="cta cta-ghost" href="#features">${esc(H.secondary)}</a></div>
    <p class="hero-req">${H.req.map(esc).join('<i></i>')}</p>
  </div>
  <div class="container hero-visual">
    <div class="tour">
      <p class="tour-sample">${esc(H.sample)}</p>
      <div class="tour-screen" id="tour-panel" role="tabpanel" aria-labelledby="tour-tab-0"><div class="tour-host"></div></div>
      <div class="tour-bar">
        <div class="tour-tabs" role="tablist" aria-label="${esc(H.tourAria)}">
          ${H.chapters.map((c, i) => `<button type="button" class="tour-tab" role="tab" id="tour-tab-${i}" aria-controls="tour-panel" aria-selected="${i === 0}" tabindex="${i === 0 ? 0 : -1}"><span class="ti">${I[c.id]}</span>${esc(c.label)}<span class="tp"></span></button>`).join('')}
        </div>
        <button type="button" class="motion-btn tour-motion" aria-label="${esc(H.pause)}">${I.pause}</button>
      </div>
      <p class="tour-caption" aria-live="polite"></p>
    </div>
  </div>
</section>

<div class="promises">
  <div class="container promise-list">${S.promises.map(p => `<div class="promise reveal"><span class="pi">${I[p.icon]}</span><h3>${esc(p.h)}</h3><p>${esc(p.p)}</p></div>`).join('')}</div>
</div>

<div id="features">${S.features.map(featureSection).join('')}</div>

<section id="map" class="section map-section" aria-labelledby="map-title">
  <div class="container">
    <div class="section-head is-center reveal">${kicker(S.map.num, S.map.label)}<h2 class="section-title" id="map-title">${esc(S.map.title)}</h2><p class="lead">${esc(S.map.lead)}</p></div>
    <div class="stage map-stage reveal" role="img" aria-label="${esc(S.map.aria)}"><div class="stage-host"></div></div>
    <div class="map-legend">${S.map.legend.map(l => `<span><i class="${l.kind}"></i>${esc(l.t)}</span>`).join('')}</div>
    <div class="stage-foot"><p class="stage-note">${esc(S.map.note)}</p>${motionButton('stage-motion')}</div>
  </div>
</section>

<section id="ai" class="ai-section" aria-labelledby="ai-title">
  <div class="container">
    <div class="section-head is-center reveal">${kicker('', S.ai.label)}<h2 class="section-title" id="ai-title">${esc(S.ai.title)}</h2><p class="lead">${esc(S.ai.lead)}</p></div>
    <div class="connect reveal">
      <div class="connect-app"><img src="/mark.png" alt="" width="48" height="48"><div><b>${esc(S.ai.app)}</b><small>${esc(S.ai.appSub)}</small></div></div>
      <div class="connect-arrow"><span>${esc(S.ai.arrow)}</span><i></i></div>
      <ul class="providers">${S.ai.providers.map(p => `<li class="provider"><img src="/media/providers/${PROVIDER_ICON[p.id]}" alt="" width="40" height="40"><div><b>${esc(p.name)}</b><small>${esc(p.acct)}</small></div><span class="cli">${esc(p.cli)}</span></li>`).join('')}</ul>
    </div>
    <div class="ai-facts">${S.ai.facts.map(f => `<div class="ai-fact reveal"><span class="fi">${I[f.icon]}</span><h3>${esc(f.h)}</h3><p>${esc(f.p)}</p>${f.link ? `<button type="button" class="fact-link" data-open-info>${esc(f.link)} ${I.arrow}</button>` : ''}</div>`).join('')}</div>
  </div>
</section>

<section id="all" class="section index-section" aria-labelledby="all-title">
  <div class="container">
    <div class="section-head is-center reveal">${kicker('', S.index.label)}<h2 class="section-title" id="all-title">${esc(S.index.title)}</h2><p class="lead">${esc(S.index.lead)}</p></div>
    <div class="index-tools">
      <label class="index-search">${I.search}<input type="search" placeholder="${esc(S.index.search)}" aria-label="${esc(S.index.searchAria)}" autocomplete="off" spellcheck="false" enterkeyhint="search"></label>
      <div class="cat-pills" role="group" aria-label="${esc(S.index.catAria)}">
        <button type="button" class="cat-pill" data-cat="" aria-pressed="true">${esc(S.index.all)}<small>${ITEMS.length}</small></button>
        ${CATEGORIES.map(c => `<button type="button" class="cat-pill" data-cat="${c}" aria-pressed="false" style="--c:${CATEGORY_COLORS[c]}"><i></i>${esc(S.categories[c])}<small>${counts[c]}</small></button>`).join('')}
      </div>
    </div>
    <p class="sr-only index-status" aria-live="polite"></p>
    <div class="index-grid collapsed">${ITEMS.map(card).join('')}</div>
    <p class="index-empty" hidden>${esc(S.index.empty)}</p>
    <div class="index-more-wrap"><button type="button" class="cta cta-ghost index-more" aria-expanded="false">${esc(S.index.more(ITEMS.length))}</button></div>
  </div>
</section>

<section id="start" class="section" aria-labelledby="start-title">
  <div class="container">
    <div class="section-head is-center reveal">${kicker('', S.start.label)}<h2 class="section-title" id="start-title">${esc(S.start.title)}</h2></div>
    <ol class="steps">${S.start.steps.map((s, i) => `<li class="step reveal"><span class="sn">${i + 1}</span><h3>${esc(s.h)}${s.opt ? `<span class="opt">${esc(s.opt)}</span>` : ''}</h3><p>${esc(s.p)}</p></li>`).join('')}</ol>
    <div class="steps-foot reveal">${downloadLink('start', 'cta cta-primary', S.start.cta)}${discordLink(S.start.discord, 'start', 'cta cta-ghost')}</div>
    <p class="steps-note">${esc(S.start.foot)}</p>
  </div>
</section>

<section id="faq" class="section" aria-labelledby="faq-title">
  <div class="container faq-wrap">
    <div class="section-head reveal">${kicker('', S.faq.label)}<h2 class="section-title" id="faq-title">${esc(S.faq.title)}</h2></div>
    <div class="faq-list">${S.faq.items.map((f, i) => `<details${f.id ? ` id="faq-${f.id}"` : ''} data-faq="${f.id || i + 1}"><summary>${esc(f.q)}<span class="pm" aria-hidden="true"></span></summary><div class="fa"><p>${esc(f.a)}</p>${f.id === 'transfer' ? `<button type="button" class="fact-link" data-open-info>${esc(S.dataDialog.title)} ${I.arrow}</button>` : ''}${f.discord ? discordLink(S.closing.discord, 'faq') : ''}</div></details>`).join('')}</div>
  </div>
</section>

<section class="closing" aria-labelledby="closing-title">
  <div class="closing-card reveal">
    <img src="/mark.png" alt="" width="72" height="72">
    <h2 id="closing-title">${S.closing.title}</h2>
    <p>${esc(S.closing.body)}</p>
    <div class="actions">${downloadLink('closing', 'cta cta-white', S.closing.cta)}${discordLink(S.closing.discord, 'closing', 'cta cta-ghost')}</div>
    <p class="req">${H.req.map(esc).join(' · ')}</p>
  </div>
</section>
</main>

<footer class="site-footer"><div class="container footer-inner">
  <a class="brand" href="${S.path}" aria-label="${esc(S.nav.brandAria)}"><img src="/mark.png" alt="" width="24" height="24"><span>Stology</span></a>
  <span class="footer-tag">${esc(S.footer.tagline)}</span>
  <div class="footer-links">
    <a href="${RELEASES_URL}" target="_blank" rel="noopener" data-track="outbound:release-notes">${esc(S.footer.release)}</a>
    ${discordLink(S.footer.discord, 'footer', '')}
    <button type="button" data-open-info>${esc(S.footer.data)}</button>
  </div>
  <p class="footer-copy">© 2026 ${esc(S.footer.copyright)}</p>
</div></footer>

<dialog id="data-dialog" class="info-dialog" aria-labelledby="data-title">
  <button type="button" class="dialog-close" aria-label="${esc(S.dataDialog.close)}">${I.close}</button>
  <img src="/mark.png" alt="" width="40" height="40">
  <h2 id="data-title">${esc(S.dataDialog.title)}</h2>
  <p>${esc(S.dataDialog.intro)}</p>
  <dl class="data-rows">${S.dataDialog.rows.map(([k, v]) => `<div><dt>${esc(k)}</dt><dd>${esc(v)}</dd></div>`).join('')}</dl>
  <p class="data-site">${esc(S.dataDialog.site)}</p>
</dialog>

<dialog id="preview-dialog" class="preview-dialog" aria-labelledby="pv-title">
  <button type="button" class="dialog-close" aria-label="${esc(S.index.dialog.close)}">${I.close}</button>
  <div class="pv-head"><p class="fc"><i></i><span class="pv-cat"></span></p><h3 id="pv-title"></h3><p class="pv-desc"></p></div>
  <div class="pv-photos" role="group" aria-labelledby="pv-title" hidden>
    ${photoTabs.map(t => `<button type="button" data-photo="${t.scene}" aria-pressed="false">${esc(t.t)}</button>`).join('')}
  </div>
  <div class="pv-stage"><div class="stage-host pv-host"></div></div>
  <dl class="pv-meta"><dt>${esc(S.index.dialog.keys)}</dt><dd class="pv-keys"></dd><dt>${esc(S.index.dialog.where)}</dt><dd class="pv-where"></dd></dl>
  <div class="pv-nav"><button type="button" class="cta cta-ghost cta-sm pv-prev">${I.prev}<span>${esc(S.index.dialog.prev)}</span></button><button type="button" class="cta cta-ghost cta-sm pv-next"><span>${esc(S.index.dialog.next)}</span>${I.next}</button></div>
</dialog>`;

/* ---------- 장면 재생 ---------- */
/** host 안에서 장면 하나를 돌린다. kind: window(첫 화면) · pane(기능 탭·미리보기) · atlas(06 섹션) */
async function play(host, sceneId, kind, options = {}) {
  const build = await loadScene(sceneId);
  return createPlayer(host, ctx => build({ ...ctx, S, lang, kind }), options);
}
/** 멈춤 단추: 사용자가 고른 상태는 장면이 바뀌어도 유지한다 */
function bindMotion(btn, getPlayer, labels = S.featureUi) {
  let paused = false;
  const sync = () => {
    btn.innerHTML = paused ? I.play : I.pause;
    btn.setAttribute('aria-label', paused ? labels.play : labels.pause);
    btn.setAttribute('aria-pressed', String(paused));
  };
  btn.addEventListener('click', () => { paused = !paused; getPlayer()?.setPaused(paused); sync(); });
  sync();
  return {
    get paused() { return paused; },
    /** 사용자가 다른 장면을 고르면 다시 움직인다 */
    resume() { if (!paused) return; paused = false; getPlayer()?.setPaused(false); sync(); },
  };
}
/** 탭 목록의 화살표 키 이동(roving tabindex) */
function bindTabKeys(tabs, select) {
  tabs.forEach((tab, i) => tab.addEventListener('keydown', e => {
    const horizontal = getComputedStyle(tab.parentElement).flexDirection.startsWith('row');
    const prevKey = horizontal ? 'ArrowLeft' : 'ArrowUp', nextKey = horizontal ? 'ArrowRight' : 'ArrowDown';
    let to = null;
    if (e.key === prevKey) to = (i - 1 + tabs.length) % tabs.length;
    else if (e.key === nextKey) to = (i + 1) % tabs.length;
    else if (e.key === 'Home') to = 0;
    else if (e.key === 'End') to = tabs.length - 1;
    if (to === null) return;
    e.preventDefault();
    tabs[to].focus();
    select(to, { user: true });
  }));
}
/** 탭 묶음: 고른 탭의 장면을 돌리고, 사용자가 고르기 전까지는 다음 탭으로 넘어간다 */
function tabbedStage({ tabs, panel, host, scenes, kind, motion, onSelect }) {
  let player = null, token = 0, auto = true, index = 0;
  const select = async (i, { user = false } = {}) => {
    if (user) { auto = false; motion.resume(); }
    index = i;
    const my = ++token;
    tabs.forEach((t, n) => { const on = n === i; t.setAttribute('aria-selected', String(on)); t.tabIndex = on ? 0 : -1; if (!on) t.style.setProperty('--p', 0); });
    panel.setAttribute('aria-labelledby', tabs[i].id);
    // 좁은 화면에서는 탭 줄만 움직여 페이지를 읽는 위치를 유지한다.
    const strip = tabs[i].parentElement;
    if (strip.scrollWidth > strip.clientWidth) {
      const rect = tabs[i].getBoundingClientRect(), bounds = strip.getBoundingClientRect();
      if (rect.left < bounds.left || rect.right > bounds.right) {
        strip.scrollLeft += rect.left - bounds.left - (bounds.width - rect.width) / 2;
      }
    }
    onSelect?.(i);
    panel.classList.add('switching');
    const build = await loadScene(scenes[i]);
    // 앞 장면이 흐려지는 동안 기다린다
    if (player && !prefersReduced()) await new Promise(r => setTimeout(r, 200));
    if (my !== token) return;
    player?.destroy();
    player = createPlayer(host, ctx => build({ ...ctx, S, lang, kind }), {
      paused: motion.paused,
      onProgress: p => tabs[i].style.setProperty('--p', p),
      onCycle: () => {
        if (!auto) return false;
        select((i + 1) % tabs.length);
        return true;
      },
    });
    requestAnimationFrame(() => requestAnimationFrame(() => { if (my === token) panel.classList.remove('switching'); }));
  };
  tabs.forEach((t, i) => t.addEventListener('click', () => { if (i !== index || auto) select(i, { user: true }); }));
  bindTabKeys(tabs, select);
  return { select, get player() { return player; } };
}

/* 첫 화면 투어 */
function mountTour() {
  const tour = $('.tour');
  const tabs = $$('.tour-tab', tour);
  const caption = $('.tour-caption', tour);
  let stage;
  const motion = bindMotion($('.tour-motion', tour), () => stage?.player, { pause: H.pause, play: H.play });
  stage = tabbedStage({
    tabs, panel: $('.tour-screen', tour), host: $('.tour-host', tour), kind: 'window', motion,
    scenes: H.chapters.map(c => TOUR_SCENES[c.id]),
    onSelect: i => { caption.innerHTML = `<strong>${esc(H.chapters[i].label)}</strong><span>${H.chapters[i].caption}</span>`; },
  });
  stage.select(0);
}

/* 핵심 기능 01–05 */
function mountFeature(section, f) {
  const tabs = $$('.ftab', section);
  const detail = $('.feature-detail', section);
  const note = $('.stage-note', section);
  const more = $('.feature-more', section);
  let stage;
  const motion = bindMotion($('.stage-motion', section), () => stage?.player);
  stage = tabbedStage({
    tabs, panel: $('.stage', section), host: $('.stage-host', section), kind: 'pane', motion,
    scenes: f.tabs.map(t => t.scene),
    onSelect: i => {
      const tab = f.tabs[i];
      detail.innerHTML = tab.d;
      note.textContent = tab.note || f.note || '';
      more.dataset.cat = tab.cat || f.cat;
      $('span', more).textContent = moreLabel(more.dataset.cat);
    },
  });
  stage.select(0);
}

/* 06 지식지도 */
async function mountMap() {
  const section = $('#map');
  let player = null;
  const motion = bindMotion($('.stage-motion', section), () => player);
  player = await play($('.stage-host', section), 'atlas', 'atlas', { paused: motion.paused });
}

/** 가까워지면 한 번 만든다(글꼴이 준비된 뒤에 치수를 잰다) */
function whenNear(el, fn, margin = '600px 0px') {
  const io = new IntersectionObserver(entries => {
    if (!entries.some(e => e.isIntersecting)) return;
    io.disconnect();
    fn();
  }, { rootMargin: margin });
  io.observe(el);
}
(document.fonts?.ready || Promise.resolve()).then(() => {
  mountTour();
  S.features.forEach(f => whenNear(document.getElementById(f.id), () => mountFeature(document.getElementById(f.id), f)));
  whenNear($('#map'), mountMap);
});

/* ---------- 모든 기능: 검색 · 분류 · 미리보기 ---------- */
const grid = $('.index-grid');
const cards = $$('.fi-card', grid);
const byId = Object.fromEntries(ITEMS.map(i => [i.id, i]));
const search = createSearch(ITEMS, S);
const index = { q: '', cat: '', expanded: false };
const indexStatus = $('.index-status');
const moreBtn = $('.index-more');
const emptyNote = $('.index-empty');
let statusTimer = 0, reordered = false;
function applyIndex() {
  const q = normQuery(index.q);
  const filtering = !!(index.cat || q);
  let n = 0;
  const ranks = new Map();
  for (const c of cards) {
    const it = byId[c.dataset.id];
    const r = q ? search.rank(it.id, q) : 0;
    const match = (!index.cat || it.cat === index.cat) && r >= 0;
    const hide = !match;
    if (c.hidden !== hide) c.hidden = hide;
    ranks.set(c, match ? r : 9);
    if (match) n++;
  }
  // 검색 중에는 더 잘 맞는 기능이 앞에 온다(같으면 원래 순서). 화면 순서와 탭 순서가 같도록 DOM을 옮긴다
  if (q) {
    const order = cards.slice().sort((a, b) => ranks.get(a) - ranks.get(b));
    if (order.some((card, i) => grid.children[i] !== card)) grid.append(...order);
    reordered = true;
  }
  else if (reordered) { grid.append(...cards); reordered = false; }
  grid.classList.toggle('collapsed', !filtering && !index.expanded);
  moreBtn.parentElement.hidden = filtering;
  moreBtn.textContent = index.expanded ? S.index.less : S.index.more(ITEMS.length);
  moreBtn.setAttribute('aria-expanded', String(index.expanded));
  emptyNote.hidden = n > 0;
  clearTimeout(statusTimer);
  statusTimer = setTimeout(() => { indexStatus.textContent = filtering ? S.index.results(n) : ''; }, 400);
}
const pills = $$('.cat-pill');
function setCategory(cat) {
  index.cat = cat;
  pills.forEach(p => p.setAttribute('aria-pressed', String(p.dataset.cat === cat)));
  applyIndex();
}
pills.forEach(p => p.addEventListener('click', () => setCategory(p.dataset.cat)));
const searchInput = $('.index-search input');
searchInput.addEventListener('input', () => { index.q = searchInput.value; applyIndex(); });
searchInput.addEventListener('keydown', e => { if (e.key === 'Escape' && searchInput.value) { e.preventDefault(); searchInput.value = ''; index.q = ''; applyIndex(); } });
moreBtn.addEventListener('click', () => {
  const before = moreBtn.getBoundingClientRect().top;
  index.expanded = !index.expanded;
  applyIndex();
  // 접으면 핵심 항목만 남아 목록이 크게 짧아진다. 버튼이 누른 자리에 그대로 남도록 스크롤을 맞춘다(바로 위에 핵심 항목이 보인다)
  if (!index.expanded) window.scrollBy({ top: moreBtn.getBoundingClientRect().top - before, behavior: 'instant' });
});
// 핵심 기능의 '이 분야 기능 모두 보기': 그 분류로 거른 목록으로 간다
$$('.feature-more').forEach(a => a.addEventListener('click', () => { searchInput.value = ''; index.q = ''; setCategory(a.dataset.cat); }));
applyIndex();

const preview = $('#preview-dialog');
let previewPlayer = null, previewId = null, previewToken = 0;
const visibleWithScene = () => $$('.fi-card', grid).filter(c => !c.hidden && byId[c.dataset.id].scene && (!grid.classList.contains('collapsed') || !c.classList.contains('extra'))).map(c => c.dataset.id);
const photoPicker = $('.pv-photos', preview);
photoPicker.addEventListener('click', e => {
  const btn = e.target.closest('[data-photo]');
  if (btn && btn.getAttribute('aria-pressed') !== 'true') openPreview('n-image', btn.dataset.photo);
});
async function openPreview(id, selectedScene) {
  const it = byId[id];
  const [name, desc, where] = S.items[id];
  const isPhoto = id === 'n-image';
  const scene = selectedScene || (isPhoto && search.wantsPhone(index.q) ? 'note-phone' : it.scene);
  photoPicker.hidden = !isPhoto;
  if (isPhoto) {
    for (const btn of $$('[data-photo]', photoPicker)) btn.setAttribute('aria-pressed', String(btn.dataset.photo === scene));
  }
  previewId = id;
  const my = ++previewToken;
  preview.style.setProperty('--c', CATEGORY_COLORS[it.cat]);
  $('.pv-cat', preview).textContent = S.categories[it.cat];
  $('#pv-title').textContent = name;
  const description = $('.pv-desc', preview);
  if (isPhoto) {
    const tab = photoTabs.find(t => t.scene === scene);
    description.textContent = tab.d + ' ' + tab.note;
  } else description.textContent = desc;
  $('.pv-keys', preview).innerHTML = it.keys ? keycaps(it.keys) : '—';
  $('.pv-where', preview).textContent = where;
  const list = visibleWithScene();
  const pos = list.indexOf(id);
  $('.pv-prev', preview).disabled = pos <= 0;
  $('.pv-next', preview).disabled = pos < 0 || pos >= list.length - 1;
  $('.pv-nav', preview).hidden = list.length < 2;
  if (!preview.open) preview.showModal();
  previewPlayer?.destroy(); previewPlayer = null;
  const host = $('.pv-host', preview);
  host.classList.toggle('is-atlas', it.scene === 'atlas');
  // 사진과 지도 모듈이 도착하기 전에 다른 카드를 열거나 창을 닫을 수 있다.
  const build = await loadScene(scene);
  if (my !== previewToken || !preview.open) return;
  const kind = scene === 'atlas' ? 'atlas' : 'pane';
  previewPlayer = createPlayer(host, ctx => build({ ...ctx, S, lang, kind }));
  track('feature_preview', { id, lang });
}
grid.addEventListener('click', e => {
  const open = e.target.closest('.fi-open');
  if (open) openPreview(open.dataset.id);
});
const step = d => { const list = visibleWithScene(); const pos = list.indexOf(previewId); const to = list[pos + d]; if (to) openPreview(to); };
$('.pv-prev', preview).addEventListener('click', () => step(-1));
$('.pv-next', preview).addEventListener('click', () => step(1));
preview.addEventListener('close', () => { if (preview.open) return; previewToken++; previewPlayer?.destroy(); previewPlayer = null; const btn = grid.querySelector(`.fi-open[data-id="${previewId}"]`); btn?.focus({ preventScroll: true }); });
preview.addEventListener('keydown', e => { if (e.key === 'ArrowRight' && !e.target.closest('input')) step(1); else if (e.key === 'ArrowLeft' && !e.target.closest('input')) step(-1); });

/* ---------- 대화상자 공통 ---------- */
for (const dlg of [preview, $('#data-dialog')]) {
  $('.dialog-close', dlg).addEventListener('click', () => dlg.close());
  dlg.addEventListener('click', e => { if (e.target === dlg) dlg.close(); });
}
const dataDialog = $('#data-dialog');
$$('[data-open-info]').forEach(b => b.addEventListener('click', () => { dataDialog.showModal(); track('data_notice_open'); }));
$$('.faq-list details').forEach(d => d.addEventListener('toggle', () => { if (d.open) track('faq_open', { id: d.dataset.faq }); }));

/* ---------- 드러나기 ---------- */
const revealObserver = new IntersectionObserver(entries => entries.forEach(entry => {
  if (!entry.isIntersecting) return;
  entry.target.classList.add('visible');
  revealObserver.unobserve(entry.target);
}), { threshold: .08, rootMargin: '0px 0px -6% 0px' });
$$('.reveal').forEach(el => revealObserver.observe(el));

/* ---------- 머리글: 스크롤 상태 · 현재 위치 · 언어 전환 ---------- */
const header = $('.site-header');
const navLinks = $$('.site-nav a');
const anchors = navLinks.map(a => a.getAttribute('href').slice(1));
let navScheduled = false;
function updateNav() {
  navScheduled = false;
  header.classList.toggle('scrolled', scrollY > 4);
  let active = '';
  for (const id of anchors) {
    const el = document.getElementById(id);
    if (el && el.getBoundingClientRect().top <= innerHeight * .35) active = id;
  }
  navLinks.forEach(a => { const on = a.getAttribute('href') === '#' + active; a.classList.toggle('active', on); if (on) a.setAttribute('aria-current', 'location'); else a.removeAttribute('aria-current'); });
}
addEventListener('scroll', () => { if (!navScheduled) { navScheduled = true; requestAnimationFrame(updateNav); } }, { passive: true });
updateNav();
$('[data-lang-link]')?.addEventListener('click', e => {
  const a = e.currentTarget;
  a.href = a.getAttribute('href').split('#')[0] + location.hash;
  track('lang_switch', { to: a.lang });
});
bindTracking();
