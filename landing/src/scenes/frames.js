// 실제 앱 화면을 재현한 프레임. 색·간격은 app-tokens.css(theme.rs)를, 배치는 2026-12 앱 화면(카드뉴스 원본 캡처)을 따른다.
// 프레임은 설계 픽셀로 그린 뒤 transform으로 줄인다. 글자(UI 크롬)는 ui-labels.js, 사용자 데이터는 i18n의 scenes에서 온다.
import { UI } from './ui-labels.js';
import { createKeyToast, createPointer, fitFrame, rectIn, centerOf } from './runtime.js';

/** window: 첫 화면의 앱 창 전체, pane: 기능 장면(가운데 카드 + 오른쪽 패널), atlas: 지식지도 */
export const FRAME = { window: [1120, 700], pane: [880, 560], atlas: [1120, 700] };

export const esc = v => String(v ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
export const h = (tag, cls, html) => { const e = document.createElement(tag); if (cls) e.className = cls; if (html != null) e.innerHTML = html; return e; };

const S_ = (d, extra = '') => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"${extra}>${d}</svg>`;
const I = {
  folder: S_('<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>'),
  folderFill: '<svg viewBox="0 0 24 24" fill="currentColor"><path d="M3 7a2 2 0 0 1 2-2h4.2l2 2H19a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>',
  note: S_('<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4M9 12h6M9 16h4"/>'),
  pdf: S_('<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4"/><path d="M9 15.5h1.2a1.3 1.3 0 0 0 0-2.6H9v4M13 12.9v3.9M15.5 16.8v-3.9h1.6" stroke-width="1.3"/>'),
  pptx: S_('<rect x="3.5" y="6" width="13" height="11" rx="1.5"/><path d="M7.5 6V4.5h13V16H16.5"/>'),
  image: S_('<rect x="3.5" y="4.5" width="17" height="15" rx="2"/><circle cx="9" cy="10" r="1.6"/><path d="M20 16l-5-5-8 8.5"/>'),
  chev: S_('<path d="M9 6l6 6-6 6"/>', ' stroke-width="2.4"'),
  chevDown: S_('<path d="M6 9l6 6 6-6"/>', ' stroke-width="2.4"'),
  plusCircle: S_('<circle cx="12" cy="12" r="9"/><path d="M12 8v8M8 12h8"/>'),
  plus: S_('<path d="M12 5v14M5 12h14"/>', ' stroke-width="2.2"'),
  book: '<svg viewBox="0 0 24 24" fill="currentColor"><path d="M6.5 3h11A1.5 1.5 0 0 1 19 4.5v13a.5.5 0 0 1-.5.5H7a1 1 0 0 0 0 2h11.5a.5.5 0 0 1 0 1H7a2.5 2.5 0 0 1-2.5-2.5v-13A2 2 0 0 1 6.5 3z"/></svg>',
  bookLine: S_('<path d="M6.5 3.5h11.5v14H7a2 2 0 0 0-2 2V5a1.5 1.5 0 0 1 1.5-1.5z"/><path d="M5 19.5a2 2 0 0 0 2 1h11"/>'),
  personCircle: S_('<circle cx="12" cy="12" r="9"/><circle cx="12" cy="10" r="3"/><path d="M6.5 18.2a6.5 6.5 0 0 1 11 0"/>'),
  archive: S_('<path d="M4 6.5h16v3.5H4zM5.5 10v9h13v-9M10 13.5h4"/>'),
  search: S_('<circle cx="11" cy="11" r="6"/><path d="M20 20l-4-4"/>', ' stroke-width="2.1"'),
  pencil: S_('<path d="M5 19l1-4L16 5l3 3L9 18z"/>'),
  spark: '<svg viewBox="0 0 24 24" fill="currentColor"><path d="M12 2.5l1.9 5.7 5.6 1.8-5.6 1.8L12 17.5l-1.9-5.7L4.5 10l5.6-1.8zM18.5 14.5l.8 2.4 2.2.8-2.2.7-.8 2.4-.8-2.4-2.2-.7 2.2-.8z"/></svg>',
  list: S_('<path d="M9 6h11M9 12h11M9 18h11M4.5 6h.01M4.5 12h.01M4.5 18h.01"/>', ' stroke-width="2"'),
  newchat: S_('<rect x="4" y="4" width="16" height="16" rx="3"/><path d="M12 8.5v7M8.5 12h7"/>'),
  up: S_('<path d="M12 19V6M6 12l6-6 6 6"/>', ' stroke-width="2.6"'),
  link: S_('<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1.5 1.5"/><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1.5-1.5"/>', ' stroke-width="1.9"'),
  mic: S_('<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"/>'),
  translate: S_('<path d="M3.5 5.5h9M8 3.5v2M10.5 5.5c-.8 3.6-3.3 6.4-6.5 8M6 8.5c1.2 2.2 2.9 3.9 5 5"/><path d="M12.5 20.5l4-9.5 4 9.5M14 17h5"/>'),
  globe: S_('<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.6 2.5 3.8 5.5 3.8 9s-1.2 6.5-3.8 9c-2.6-2.5-3.8-5.5-3.8-9S9.4 5.5 12 3z"/>'),
  swap: S_('<path d="M7 7h12l-3-3M17 17H5l3 3"/>'),
  sidebar: S_('<rect x="3.5" y="5" width="17" height="14" rx="2.5"/><path d="M9.5 5v14"/>'),
  panelRight: S_('<rect x="3.5" y="5" width="17" height="14" rx="2.5"/><path d="M14.5 5v14"/>'),
  back: S_('<path d="M15 6l-6 6 6 6"/>', ' stroke-width="2.2"'),
  forward: S_('<path d="M9 6l6 6-6 6"/>', ' stroke-width="2.2"'),
  reload: S_('<path d="M19 12a7 7 0 1 1-2.1-5M19 4.5V9h-4.5"/>'),
  x: S_('<path d="M6 6l12 12M18 6L6 18"/>', ' stroke-width="2.2"'),
  check: S_('<path d="M5 12.5l4.5 4.5L19 7.5"/>', ' stroke-width="2.4"'),
  copy: S_('<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 8V5.5A1.5 1.5 0 0 0 14.5 4h-9A1.5 1.5 0 0 0 4 5.5v9A1.5 1.5 0 0 0 5.5 16H8"/>'),
  quote: '<svg viewBox="0 0 12 12" fill="currentColor"><path d="M5.1 2.8C3.8 4.1 3.3 5.3 3.3 6.4c.8.1 1.2.6 1.2 1.4 0 .9-.5 1.5-1.3 1.5-1 0-1.6-.8-1.6-2.1 0-1.8 1.1-3.6 3-5zM9.8 2.8C8.5 4.1 8 5.3 8 6.4c.8.1 1.2.6 1.2 1.4 0 .9-.5 1.5-1.3 1.5-1 0-1.6-.8-1.6-2.1 0-1.8 1.1-3.6 3-5z"/></svg>',
  finder: S_('<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M12 4v16M8 9v2M16 9v2M7 15c1.5 1.3 3 2 5 2s3.5-.7 5-2"/>'),
  wand: S_('<path d="M4 20L15 9M14 4v3M19.5 9.5h-3M17.8 5.7l-2 2M9.5 4.5l.8 1.6M20 14l-1.6-.8"/>'),
  refresh: S_('<path d="M20 11a8 8 0 0 0-14.7-3.6M4 4.5v4h4M4 13a8 8 0 0 0 14.7 3.6M20 19.5v-4h-4"/>'),
  trash: S_('<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13"/>'),
  rename: S_('<path d="M4 7h11M4 12h7M4 17h7M15 19l1-3.5 5-5 2.5 2.5-5 5z"/>'),
  // PDF 도구(pdf_annotations.rs 순서)
  read: S_('<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4M9 12h6M9 16h6"/>'),
  select: '<svg viewBox="0 0 24 24" fill="currentColor"><path d="M6 3l12 10-5 .5 3 6.5-2.4 1.1-3-6.6L6 18z"/></svg>',
  'area-select': S_('<rect x="4" y="5" width="16" height="14" rx="1.5"/>', ' stroke-dasharray="3 2.6"'),
  highlight: S_('<path d="M14 4l6 6-8 8H8l-2-2z"/><path d="M4 20h16"/>'),
  area: '<svg viewBox="0 0 24 24" fill="currentColor"><rect x="4" y="6" width="16" height="12" rx="2"/></svg>',
  box: S_('<rect x="4" y="6" width="16" height="12" rx="2"/>'),
  bubble: S_('<path d="M4 5h16v11H10l-5 4z"/><path d="M8 9h8M8 12h5"/>'),
  pen: S_('<path d="M12 3l3.2 3.2L7 19H3.8v-3.2z"/><path d="M14 7l3-3 3 3-3 3"/>'),
  undo: S_('<path d="M9 7L4 12l5 5"/><path d="M4 12h10a5 5 0 0 1 0 10h-2"/>'),
  redo: S_('<path d="M15 7l5 5-5 5"/><path d="M20 12H10a5 5 0 0 0 0 10h2"/>'),
  // 다이어그램 도구
  rect: S_('<rect x="4" y="6" width="16" height="12" rx="1.5"/>'),
  ellipse: S_('<ellipse cx="12" cy="12" rx="8.5" ry="6"/>'),
  diamond: S_('<path d="M12 4l8 8-8 8-8-8z"/>'),
  arrow: S_('<path d="M5 19L19 5M10 5h9v9"/>'),
  nib: S_('<path d="M12 4l5 11-5 5-5-5zM12 4v8"/>'),
  text: '<svg viewBox="0 0 28 24" fill="currentColor"><text x="0" y="17" font-size="13" font-weight="600" font-family="SUIT, sans-serif">가가</text></svg>',
};
export const icon = name => I[name] || '';
const fileIcon = type => icon(type === 'pdf' ? 'pdf' : type === 'pptx' ? 'pptx' : type === 'image' ? 'image' : 'note');
const BADGE = { pdf: 'PDF', pptx: 'PPTX', image: 'IMG' };

/* ---------- 프레임 ---------- */
export function mountFrame(root, kind, extraClass = '') {
  const [w, hgt] = FRAME[kind];
  const wrap = h('div', `app-frame-wrap wrap-${kind}`);
  // 장면은 보여 주기만 한다. 재현한 단추가 키보드 초점을 받거나 화면 낭독기가 앱 글자를 읽지 않게 막고,
  // 설명은 장면 밖의 탭 이름·캡션·설명 문구(지식지도는 무대의 aria-label)가 맡는다
  wrap.inert = true;
  wrap.setAttribute('aria-hidden', 'true');
  const frame = h('div', `app-frame app-frame-${kind} ${extraClass}`);
  frame.style.width = w + 'px'; frame.style.height = hgt + 'px';
  wrap.appendChild(frame); root.appendChild(wrap);
  const cam = fitFrame(wrap, frame, w, hgt);
  (root._cleanup ||= []).push(cam.stop);
  return { wrap, frame, w, h: hgt, cam };
}

/* ---------- 글자 ---------- */
/** `**굵게**`를 풀어 글자 span 배열을 만든다. typed면 보이지 않는 상태로 시작한다 */
export function richChars(text, typed = false) {
  const out = [];
  String(text).split(/(\*\*[^*]+\*\*)/).forEach(part => {
    const bold = part.startsWith('**') && part.endsWith('**') && part.length > 4;
    for (const c of bold ? part.slice(2, -2) : part) {
      const s = h('span', 'ch' + (typed ? '' : ' on') + (bold ? ' b' : ''));
      s.textContent = c; out.push(s);
    }
  });
  return out;
}
export const plain = text => String(text).replace(/\*\*/g, '');

/* ---------- 본문 줄(블록) ---------- */
export function makeLine(spec) {
  const { kind = 'p', text = '', typed = false } = spec;
  const el = h('div', `ln ${kind}`), pre = h('span', 'pre'), tx = h('span', 'tx');
  el.append(pre, tx);
  const chars = richChars(text, typed);
  chars.forEach(c => tx.appendChild(c));
  const caret = h('i', 'caret');
  const line = {
    el, pre, tx, chars, caret, kind, text: plain(text),
    setKind(k, opts = {}) {
      el.className = `ln ${k}${el.classList.contains('blocksel') ? ' blocksel' : ''}`; line.kind = k;
      pre.innerHTML = k === 'ul' ? '<i class="dot"></i>' : k === 'ol' ? `<span class="num">${opts.n || 1}.</span>` : k === 'check' ? `<i class="cb${opts.checked ? ' checked' : ''}"></i>` : k === 'code' ? `<span class="lang">${esc(opts.lang || '')}</span>` : '';
      el.style.marginLeft = opts.indent ? `${opts.indent * 22}px` : '';
    },
    check(on = true) { pre.querySelector('.cb')?.classList.toggle('checked', on); },
    caretOn() { tx.appendChild(caret); }, caretOff() { caret.remove(); },
    caretAt(i) { if (chars[i]) chars[i].before(caret); else tx.appendChild(caret); },
    showAll() { chars.forEach(c => c.classList.add('on')); },
    hideRange(from, to) { for (let i = from; i < to; i++) chars[i].classList.remove('on'); },
    range(sub) { const i = line.text.indexOf(sub); return i < 0 ? [0, chars.length] : [[...line.text.slice(0, i)].length, [...line.text.slice(0, i)].length + [...sub].length]; },
    block(on = true) { el.classList.toggle('blocksel', on); },
  };
  line.setKind(kind, spec.opts || {});
  return line;
}

/**
 * 다이어그램 그림. 다이어그램 캔버스(⌘⇧D)에서 그려 노트에 들어간 모양(2026-12 앱 캡처)을 따른다.
 * spec: { top:[3], bottom:[3] } 위 줄은 색 상자와 가로 화살표, 아래 줄은 흰 상자와 세로 화살표.
 * width: 그림 폭(설계 px). 부품은 순서대로 reveal(i)로 켠다(상자 6개, 화살표 5개).
 */
export function diagramFigure(spec, { width = 480, shown = true, labels = true } = {}) {
  const W = width, bw = W * .25, gap = (W - bw * 3 - W * .02) / 2, x0 = W * .01;
  const th = W * .105, bh = W * .118, vy = W * .12, H = th + vy + bh;
  const el = h('div', 'dgm');
  el.style.width = W + 'px'; el.style.height = H + 'px';
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`); svg.setAttribute('width', W); svg.setAttribute('height', H);
  el.appendChild(svg);
  const parts = [];
  const box = (x, y, w, hh, fill, text) => {
    const b = h('div', `bx f${fill}${shown ? ' on' : ''}`);
    Object.assign(b.style, { left: x + 'px', top: y + 'px', width: w + 'px', height: hh + 'px' });
    const t = h('span', 'bt'); if (labels) t.textContent = text; b.appendChild(t);
    el.appendChild(b); return b;
  };
  const arrow = d => {
    const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
    p.setAttribute('d', d); p.setAttribute('class', `ar${shown ? ' on' : ''}`); svg.appendChild(p); return p;
  };
  const tops = spec.top.map((text, i) => box(x0 + i * (bw + gap), 0, bw, th, i, text));
  const bottoms = spec.bottom.map((text, i) => box(x0 + i * (bw + gap), th + vy, bw, bh, 3, text));
  const hArrows = [0, 1].map(i => { const x1 = x0 + i * (bw + gap) + bw, x2 = x1 + gap, y = th / 2; return arrow(`M${x1} ${y}H${x2 - 1}M${x2 - 7} ${y - 4.5}L${x2 - 1} ${y}L${x2 - 7} ${y + 4.5}`); });
  const vArrows = [0, 1, 2].map(i => { const x = x0 + i * (bw + gap) + bw / 2, y1 = th, y2 = th + vy; return arrow(`M${x} ${y1}V${y2 - 1}M${x - 4.5} ${y2 - 7}L${x} ${y2 - 1}L${x + 4.5} ${y2 - 7}`); });
  // 그리는 순서: 위 상자 → 가로 화살표 → … → 세로 화살표 → 아래 상자
  parts.push(tops[0], hArrows[0], tops[1], hArrows[1], tops[2], vArrows[0], bottoms[0], vArrows[1], bottoms[1], vArrows[2], bottoms[2]);
  return {
    el, parts, tops, bottoms, width: W, height: H,
    reveal(i) { const p = parts[i]; if (p) p.classList.add('on'); },
    label(b, text) { b.querySelector('.bt').textContent = text; },
  };
}
/** 노트 속 다이어그램 블록 */
export function diagramBlock(spec, { shown = true, width = 470 } = {}) {
  const el = h('div', 'ln diagram');
  const fig = diagramFigure(spec, { width, shown });
  el.appendChild(fig.el);
  return { el, fig, kind: 'diagram', reveal: i => fig.reveal(i), block(on = true) { el.classList.toggle('blocksel', on); } };
}
/** 표 블록. cells는 행 배열, 첫 행은 머리행 */
export function tableBlock(rows, { typed = false } = {}) {
  const el = h('div', 'ln table');
  const table = h('table');
  const cells = rows.map((r, ri) => {
    const tr = h('tr');
    const out = r.map(text => { const td = h(ri ? 'td' : 'th'); const chars = richChars(text, typed); chars.forEach(c => td.appendChild(c)); tr.appendChild(td); return { td, chars }; });
    table.appendChild(tr); return out;
  });
  el.appendChild(table);
  return { el, cells, kind: 'table', block(on = true) { el.classList.toggle('blocksel', on); } };
}

/* ---------- 창 머리(titlebar) ---------- */
function buildTitlebar({ crop = false } = {}) {
  return h('div', `titlebar${crop ? ' crop' : ''}`, `${crop ? '' : `<i class="tl r"></i><i class="tl y"></i><i class="tl g"></i><span class="tb-ico tb-side">${icon('sidebar')}</span>`}<span class="tb-right"><span class="tb-ico tb-globe" title="브라우저 열기 또는 닫기">${icon('globe')}</span><span class="tb-ico off">${icon('swap')}</span><span class="tb-ico">${icon('plus')}</span><span class="tb-ico">${icon('panelRight')}</span></span>`);
}

/* ---------- 왼쪽 사이드바 ---------- */
export function buildLeftBar(S, { connected = true } = {}) {
  const el = h('aside', 'left-bar');
  el.innerHTML = `<div class="lb-head">${UI.workspaceHeader}</div><div class="lb-add">${icon('plusCircle')}<span>${UI.addWorkspace}</span></div><i class="lb-rule"></i>` +
    S.scenes.subjects.map((s, i) => `<div class="lb-row${i === 0 ? ' selected' : ''}">${icon(i === 0 ? 'book' : 'bookLine')}<span>${esc(s)}</span></div>`).join('') +
    `<div class="lb-foot"><div class="lb-item">${icon('spark')}<span>${UI.aiSettings}</span></div><div class="lb-item lb-connect">${icon('personCircle')}<span>${UI.connect}</span></div><div class="lb-hint${connected ? ' on' : ''}">${connected ? UI.connectedHint : UI.connectHint}</div><div class="lb-local">${UI.localNote}</div></div>`;
  return el;
}

/* ---------- 오른쪽 패널(자료 / AI) ---------- */
export function buildSidePanel(S, { mode = 'materials', selected = 'note', drafts = 'personal', draftRows = [], suggestions = 0 } = {}) {
  const el = h('aside', 'side-panel');
  const T = S.scenes;
  const treeHtml = T.tree.map(f => `<div class="tree-row folder${f.open ? ' open' : ''}" data-key="${f.key}"><span class="chev">${icon('chevDown')}</span>${icon('folderFill')}<span class="name">${esc(f.name)}</span></div>` +
    (f.open ? f.items.map(it => itemRow(it, selected)).join('') : '')).join('');
  el.innerHTML = `
    <div class="tabs"><button class="tab tab-materials${mode === 'materials' ? ' on' : ''}">${icon('folder')}<span>${UI.tabs.materials}</span></button><button class="tab tab-ai${mode === 'ai' ? ' on' : ''}">${icon('spark')}<span>${UI.tabs.ai}</span></button></div>
    <div class="panel-body body-materials${mode === 'materials' ? ' on' : ''}">
      <div class="sp-section">${icon('archive')}<b>${UI.archive}</b><small>${UI.fresh(T.fresh)}</small></div>
      <div class="sp-searchrow"><div class="sp-search">${icon('search')}<span>${UI.search}</span></div><button class="sp-spark" title="${UI.chat.suggestions}">${icon('spark')}<i class="count"${suggestions ? '' : ' hidden'}>${suggestions}</i></button></div>
      <div class="tree">${treeHtml}</div>
      <div class="drafts">
        <div class="drafts-head">${icon('pencil')}<b>${UI.drafts}</b><span class="seg"><i class="seg-p${drafts === 'personal' ? ' on' : ''}">${UI.draftSeg[0]}</i><i class="seg-a${drafts === 'ai' ? ' on' : ''}">${UI.draftSeg[1]}</i></span></div>
        <div class="drafts-list">${draftRows.length ? draftRows.map(draftRow).join('') : `<p class="drafts-empty">${UI.noDrafts}</p>`}</div>
      </div>
    </div>
    <div class="panel-body body-ai${mode === 'ai' ? ' on' : ''}">
      <div class="ai-top"><span class="ico">${icon('list')}</span><div class="sp-search">${icon('search')}<span>${UI.chat.searchChats}</span></div><button class="newchat">${icon('newchat')}<span>${UI.chat.newChat}</span></button></div>
      <div class="ai-scroll"><div class="ai-msgs"></div></div>
      <div class="composer-wrap">
        <div class="chips"></div>
        <div class="composer"><div class="field"><span class="ph">${UI.chat.placeholder}</span><span class="typed"></span></div>
          <div class="crow"><span class="c-plus">${icon('plus')}</span><span class="c-model"><i class="dot"></i><span>${UI.chat.model}</span>${icon('chevDown')}</span><span class="c-effort"><span>${UI.chat.effort}</span>${icon('chevDown')}</span><button class="c-send" aria-label="${UI.chat.send}">${icon('up')}</button></div></div>
        <p class="ai-hint">${UI.chat.hint}</p>
      </div>
    </div>`;
  const q = sel => el.querySelector(sel);
  const msgs = q('.ai-msgs'), field = q('.composer .typed'), ph = q('.composer .ph'), send = q('.c-send'), chips = q('.chips');
  const api = {
    el,
    rows: () => Object.fromEntries([...el.querySelectorAll('.tree-row')].map(r => [r.dataset.key, r])),
    row: key => el.querySelector(`.tree-row[data-key="${key}"]`),
    tabs: { materials: q('.tab-materials'), ai: q('.tab-ai') },
    spark: q('.sp-spark'),
    switchTo(next) {
      ['materials', 'ai'].forEach(m => { q(`.tab-${m}`).classList.toggle('on', m === next); q(`.body-${m}`).classList.toggle('on', m === next); });
    },
    select(key) { el.querySelectorAll('.tree-row').forEach(r => r.classList.toggle('selected', r.dataset.key === key)); },
    hot(key, on = true) { el.querySelectorAll('.tree-row').forEach(r => r.classList.toggle('hot', on && r.dataset.key === key)); },
    /** 폴더 아래(또는 새 폴더)에 줄을 넣는다 */
    addRow(folderKey, item, { folderName } = {}) {
      let folder = api.row(folderKey);
      if (!folder) {
        folder = h('div', 'tree-row folder open new', `<span class="chev">${icon('chevDown')}</span>${icon('folderFill')}<span class="name">${esc(folderName)}</span>`);
        folder.dataset.key = folderKey; q('.tree').appendChild(folder);
      }
      let after = folder;
      while (after.nextElementSibling && !after.nextElementSibling.classList.contains('folder')) after = after.nextElementSibling;
      const row = h('div', '', itemRow(item, null)).firstElementChild;
      row.classList.add('new');
      after.after(row);
      return row;
    },
    setSuggestions(n) { const c = q('.sp-spark .count'); c.hidden = !n; c.textContent = n; api.spark.classList.toggle('has', !!n); },
    drafts(which, rows) {
      q('.seg-p').classList.toggle('on', which === 'personal'); q('.seg-a').classList.toggle('on', which === 'ai');
      if (rows) q('.drafts-list').innerHTML = rows.length ? rows.map(draftRow).join('') : `<p class="drafts-empty">${UI.noDrafts}</p>`;
    },
    ai: {
      msgs, field, ph, send, chips,
      scroll: q('.ai-scroll'),
      /** 입력창에 글자를 넣는다(보이지 않는 상태). 반환값은 글자 span */
      type(text) { const cs = richChars(text, true); cs.forEach(c => field.appendChild(c)); return cs; },
      startTyping() { ph.classList.add('off'); field.appendChild(h('i', 'caret')); },
      clear() { field.replaceChildren(); ph.classList.remove('off'); send.classList.remove('on'); },
      ready(on = true) { send.classList.toggle('on', on); },
      chip(text, { keys } = {}) { const c = h('span', 'chip', `<span>${esc(text)}</span>${keys ? `<small>${keys}</small>` : ''}${icon('x')}`); chips.appendChild(c); requestAnimationFrame(() => c.classList.add('on')); return c; },
      clearChips() { chips.replaceChildren(); },
      user(text, { tag } = {}) {
        const m = h('div', 'msg user');
        if (tag) m.appendChild(h('div', 'tag', esc(tag)));
        m.appendChild(h('div', 'bubble', esc(plain(text))));
        msgs.appendChild(m); requestAnimationFrame(() => m.classList.add('on'));
        return m;
      },
      /** 답변 말풍선. 글자는 보이지 않는 상태로 만들고 장면이 차례로 켠다 */
      answer(paras, { sources = [], status = false } = {}) {
        const m = h('div', 'msg ai'), b = h('div', 'bubble');
        const chars = [];
        if (status) b.appendChild(h('div', 'writing', `<i></i>${UI.chat.writing}`));
        paras.forEach(p => { const para = h('p', 'para'); richChars(p, true).forEach(c => { para.appendChild(c); chars.push(c); }); b.appendChild(para); });
        let src = null;
        if (sources.length) {
          src = h('div', 'src', `<b>${UI.chat.sources}</b>` + sources.map(([t, p]) => `<span class="src-link">${icon('pdf')}<span>${esc(UI.chat.page(t, p))}</span></span>`).join(''));
          b.appendChild(src);
        }
        const acts = h('div', 'acts', UI.chat.acts.map((a, i) => `<span data-act="${i}">${a}</span>`).join(''));
        m.append(b, acts);
        msgs.appendChild(m); requestAnimationFrame(() => m.classList.add('on'));
        return { el: m, chars, src, acts, act: i => acts.querySelector(`[data-act="${i}"]`), done() { b.querySelector('.writing')?.remove(); src?.classList.add('on'); acts.classList.add('on'); } };
      },
    },
  };
  return api;
}
function itemRow(it, selected) {
  return `<div class="tree-row item${selected === it.key ? ' selected' : ''}" data-key="${it.key}" data-type="${it.type}">${fileIcon(it.type)}<span class="name">${esc(it.name)}</span>${BADGE[it.type] ? `<span class="badge ${it.type}">${BADGE[it.type]}</span>` : ''}</div>`;
}
function draftRow(r) { return `<div class="draft-row${r.hot ? ' hot' : ''}">${icon('note')}<span class="name">${esc(r.title)}</span><small>${esc(r.when || '')}</small></div>`; }

/* ---------- 문서 카드 ---------- */
export function buildDocCard(S, { title, sub, meta = UI.docMeta, blocks = [], foot = UI.local } = {}) {
  const N = S.scenes.note;
  const el = h('section', 'doc-card');
  el.innerHTML = `<header class="doc-head"><div class="dh"><h2 class="doc-title">${esc(title ?? N.title)}</h2><p class="doc-sub">${esc(sub ?? UI.docSub(N.folder))}</p></div><div class="doc-actions"><span class="da-meta">${esc(meta)}</span><button class="da">${UI.del}</button><button class="da">${UI.save}</button></div></header>
    <div class="doc-body"><div class="doc-flow"></div></div>
    <footer class="doc-foot"><span class="foot-status">${esc(foot)}</span><button class="pill-btn">${UI.openMap}</button></footer>`;
  const flow = el.querySelector('.doc-flow');
  const add = spec => {
    const b = spec.kind === 'diagram' ? diagramBlock(spec.spec, { shown: !spec.typed, width: spec.width }) : spec.kind === 'table' ? tableBlock(spec.rows, { typed: spec.typed }) : spec.kind === 'hr' ? { el: h('div', 'ln hr', '<i></i>'), kind: 'hr' } : makeLine(spec);
    flow.appendChild(b.el); return b;
  };
  const lines = blocks.map(add);
  return {
    el, flow, lines, add,
    title: el.querySelector('.doc-title'), sub: el.querySelector('.doc-sub'), meta: el.querySelector('.da-meta'),
    mapBtn: el.querySelector('.pill-btn'),
    setFoot(text) { el.querySelector('.foot-status').textContent = text; },
    scrollTo(y) { flow.style.transform = `translateY(${-y}px)`; },
  };
}

/* ---------- PDF 카드 ---------- */
export function buildPdfCard(S, { tool = 'read', title, which = 'pdf' } = {}) {
  const P = which === 'pptx' ? S.scenes.pptx : S.scenes.pdf;
  const el = h('section', 'doc-card pdf-card');
  const tools = UI.tools.map(t => `<button class="tool${t.id === tool ? ' on' : ''}" data-tool="${t.id}" title="${t.label}">${icon(t.id === 'note' ? 'bubble' : t.id)}</button>`).join('');
  el.innerHTML = `<header class="doc-head"><div class="dh"><h2 class="doc-title">${esc(title ?? P.file)}</h2><p class="doc-sub">${UI.pdfSub}</p></div><div class="doc-actions"><span class="da-meta">${UI.docMeta}</span><button class="da">${UI.del}</button><button class="da">${UI.save}</button></div></header>
    <div class="pdf-tools"><div class="toolbar">${tools}</div><div class="pdf-status"><span>${UI.pdfSaved}</span></div></div>
    <div class="pdf-scroll"><div class="pdf-flow">
      <div class="pdf-page"><div class="pg">
        <div class="course">${esc(P.course)}</div><div class="pdf-h1">${esc(P.title)}</div><div class="pdf-sub">${esc(P.sub)}</div><hr>
        <div class="pdf-h2" data-h="1">${esc(P.h2)}</div>
        ${P.lines.map((l, i) => `<div class="pdf-p" data-p="${i}"><span class="hl">${esc(l)}</span></div>`).join('')}
        <div class="pdf-fig">${orbitFigure(P.months)}</div>
        <div class="pdf-foot">${esc(P.footer)}</div>
        <div class="anno-layer"><svg></svg></div></div></div>
      <div class="pdf-page next"><div class="pg"><div class="course">${esc(P.course2 || P.course)}</div><div class="pdf-h1 sm">${esc(P.next || '')}</div></div></div>
    </div><span class="bar"></span></div>
    <footer class="doc-foot"><span class="foot-status">${UI.pdfSaved}</span><button class="pill-btn off">${UI.openMap}</button></footer>`;
  const page = el.querySelector('.pdf-page .pg'), layer = el.querySelector('.anno-layer'), status = el.querySelector('.pdf-status span');
  return {
    el, page, layer, svg: layer.querySelector('svg'),
    p: [...el.querySelectorAll('.pdf-p .hl')], pWrap: [...el.querySelectorAll('.pdf-p')], h2: el.querySelector('[data-h="1"]'), fig: el.querySelector('.pdf-fig'),
    toolbar: { set(id) { el.querySelectorAll('.tool').forEach(b => b.classList.toggle('on', b.dataset.tool === id)); }, button(id) { return el.querySelector(`.tool[data-tool="${id}"]`); } },
    setStatus(text, busy = false) { status.textContent = text; status.parentElement.classList.toggle('busy', busy); el.querySelector('.foot-status').textContent = text; },
  };
}
/** 강의 PDF 속 그림: 기울어진 지구와 태양 고도. months는 [6월, 12월] 표기 */
export function orbitFigure(months = ['6월', '12월']) {
  return `<svg viewBox="0 0 260 92" aria-hidden="true">
    <circle cx="34" cy="46" r="17" fill="#f9bd3a"/><circle cx="34" cy="46" r="11" fill="#ffd767"/><g stroke="#f6b93b" stroke-width="1.6" stroke-linecap="round"><path d="M34 21v-6M34 77v-6M9 46H3M65 46h-6M16 28l-4-4M56 68l-4-4M16 64l-4 4M56 24l-4 4"/></g>
    <ellipse cx="150" cy="48" rx="88" ry="22" fill="none" stroke="#c9cbe0" stroke-dasharray="3 4"/>
    <g transform="translate(222 48) rotate(23.5)"><circle r="13" fill="#5b8def"/><path d="M-13 0a13 13 0 0 0 26 0" fill="#3f6fd1"/><path d="M0-20v40" stroke="#1d1e30" stroke-width="1.4"/></g>
    <g transform="translate(86 48) rotate(23.5)"><circle r="9" fill="#5b8def"/><path d="M-9 0a9 9 0 0 0 18 0" fill="#3f6fd1"/><path d="M0-14v28" stroke="#1d1e30" stroke-width="1.2"/></g>
    <text x="222" y="86" font-size="9" fill="#7d7f98" text-anchor="middle">${esc(months[0])}</text><text x="86" y="78" font-size="9" fill="#7d7f98" text-anchor="middle">${esc(months[1])}</text></svg>`;
}

/* ---------- 조립 ---------- */
/**
 * buildApp(root, { S, reduced, kind, panel, doc, connected })
 * kind=window: 창 머리 + 왼쪽 사이드바 + 가운데 + 오른쪽 패널, kind=pane: 가운데 + 오른쪽 패널(panel:false면 가운데만)
 */
export function buildApp(root, { S, reduced, kind = 'pane', panel = {}, doc = null, connected = true, titlebar = false, extraClass = '' }) {
  const { frame, wrap, cam } = mountFrame(root, kind, `layout-${kind}${panel === false ? ' no-panel' : ''}${titlebar && kind === 'pane' ? ' with-bar' : ''} ${extraClass}`);
  let left = null;
  if (kind === 'window') { frame.appendChild(buildTitlebar()); left = buildLeftBar(S, { connected }); frame.appendChild(left); }
  else if (titlebar) frame.appendChild(buildTitlebar({ crop: true }));
  const center = h('div', 'center');
  frame.appendChild(center);
  const side = panel === false ? null : buildSidePanel(S, panel);
  if (side) frame.appendChild(side.el);
  const app = {
    frame, wrap, cam, left, center, panel: side,
    globe: frame.querySelector('.tb-globe'),
    toast: createKeyToast(frame, { reduced }),
    pointer: createPointer(frame, FRAME[kind][0] * .62, FRAME[kind][1] * .7),
    R: el => rectIn(frame, el),
    C: (el, fx, fy) => centerOf(frame, el, fx, fy),
    /** 좁은 화면에서 카메라가 따라갈 곳. el 또는 null */
    focus(el, pad = 0) { if (!el) return cam.focus(null); const r = rectIn(frame, el); cam.focus({ x: r.x - pad, y: r.y - pad, w: r.w + pad * 2, h: r.h + pad * 2 }); },
    doc: null, pdf: null,
    showDoc(opts) { const d = buildDocCard(S, opts); center.replaceChildren(d.el); app.doc = d; return d; },
    showPdf(opts) { const p = buildPdfCard(S, opts); center.replaceChildren(p.el); app.pdf = p; return p; },
    show(el) { center.replaceChildren(el); return el; },
  };
  app.pointer.el.classList.add('hidden');
  if (doc) app.showDoc(doc);
  return app;
}

/* ---------- 겹쳐 뜨는 요소 ---------- */
function floating(frame, cls, html, x, y) {
  const el = h('div', cls, html);
  if (x != null) el.style.left = x + 'px'; // 좌표를 주지 않으면 자리는 CSS(가운데·아래 가운데 등)가 정한다
  if (y != null) el.style.top = y + 'px';
  frame.appendChild(el);
  return el;
}
const toggler = el => ({ el, show() { el.classList.add('on'); }, hide() { el.classList.remove('on'); }, remove() { el.remove(); } });

export function contextMenu(frame, x, y, items) {
  const el = floating(frame, 'ctx-menu', items.map(it => it === '-' ? '<hr>' : `<div class="mi${it.disabled ? ' off' : ''}" data-mi="${it.id || ''}">${it.icon ? icon(it.icon) : '<i class="sp"></i>'}<span>${esc(it.label)}</span>${it.keys ? `<small>${it.keys}</small>` : ''}</div>`).join(''), x, y);
  return { ...toggler(el), item: id => el.querySelector(`[data-mi="${id}"]`), hot(id) { el.querySelectorAll('.mi').forEach(m => m.classList.toggle('hot', m.dataset.mi === id)); } };
}

/** `/` 블록 메뉴(quick_tools.rs). 글자를 입력하면 그 글자로 시작하는 항목만 남는다 */
const SLASH_GLYPH = ['H1', 'H2', 'H3', '•', '1.', '☑', '❝', '{ }', '⊞', '—', '◇'];
export function slashMenu(frame, x, y) {
  const el = floating(frame, 'slash-menu', UI.slash.map(([label, hint], i) => `<div class="sm-row" data-i="${i}"><span class="sm-ico">${SLASH_GLYPH[i]}</span><span class="sm-label">${label}</span><small>${esc(hint)}</small></div>`).join(''), x, y);
  const rows = [...el.querySelectorAll('.sm-row')];
  return {
    ...toggler(el), rows,
    filter(q) { const k = q.toLowerCase(); rows.forEach((r, i) => { const [title, , words] = UI.slash[i]; r.hidden = !!q && ![title, ...words].some(w => w.startsWith(k)); }); const first = rows.find(r => !r.hidden); rows.forEach(r => r.classList.toggle('hot', r === first)); },
    hot(i) { rows.forEach((r, j) => r.classList.toggle('hot', j === i)); },
  };
}
/** 글자를 고르면 뜨는 서식 막대 */
export function formatBar(frame, x, y) {
  const el = floating(frame, 'fmt-bar', '<b data-f="b">B</b><i data-f="i">I</i><u data-f="u">U</u><s data-f="s">S</s><code data-f="code">‹›</code><mark data-f="mark">H</mark><span data-f="a">' + icon('link') + '</span>', x, y);
  return { ...toggler(el), hot(f) { el.querySelectorAll('[data-f]').forEach(b => b.classList.toggle('hot', b.dataset.f === f)); } };
}
export function analysisDialog(frame, name, provider = UI.chat.provider) {
  const el = floating(frame, 'app-dialog', `<img src="/mark.png" alt=""><h4>${UI.analysis.title}</h4><p>${esc(UI.analysis.body(name, provider))}</p><div class="btns"><button>${UI.analysis.cancel}</button><button class="hot">${UI.analysis.start}</button></div>`);
  return { ...toggler(el), start: el.querySelector('.hot') };
}
/** 자동 정리 동의 창(chat_panel.rs) */
export function consentAlert(frame) {
  const el = floating(frame, 'app-dialog consent', `<img src="/mark.png" alt=""><h4>${UI.consent.title}</h4><p>${UI.consent.body}</p><div class="btns col">${UI.consent.buttons.map((b, i) => `<button data-b="${i}"${i === 0 ? ' class="hot"' : ''}>${b}</button>`).join('')}</div>`);
  return { ...toggler(el), button: i => el.querySelector(`[data-b="${i}"]`) };
}
/** 모델 메뉴(composer의 모델 칩) */
export function modelMenu(frame, x, y, { current = 1 } = {}) {
  const dots = ['on', 'on'];
  const el = floating(frame, 'menu-drop model-menu', UI.chat.modelMenu.map((m, i) => `<div class="mi" data-i="${i}"><span class="ck">${i === current ? icon('check') : ''}</span><i class="dot ${dots[i]}"></i><span>${m}</span></div>`).join('') + `<hr><div class="mi plain">${icon('refresh')}<span>목록 새로고침…</span></div><div class="mi plain">${icon('spark')}<span>${UI.chat.excerpt}</span></div>`, x, y);
  return { ...toggler(el), hot(i) { el.querySelectorAll('.mi').forEach(m => m.classList.toggle('hot', m.dataset.i === String(i))); }, pick(i) { el.querySelectorAll('.mi[data-i]').forEach(m => { m.querySelector('.ck').innerHTML = m.dataset.i === String(i) ? icon('check') : ''; }); } };
}
/** 노력 칩 메뉴 */
export function effortMenu(frame, x, y, items, current = 0) {
  const el = floating(frame, 'menu-drop effort-menu', items.map((m, i) => `<div class="mi" data-i="${i}"><span class="ck">${i === current ? icon('check') : ''}</span><span>${m}</span></div>`).join(''), x, y);
  return { ...toggler(el), hot(i) { el.querySelectorAll('.mi').forEach(m => m.classList.toggle('hot', m.dataset.i === String(i))); } };
}
/** 정리 제안 팝업. items: [{title, chip, desc}] */
export function suggestPopover(frame, x, y, items) {
  const L = UI.suggest;
  const el = floating(frame, 'suggest-pop', `<div class="sg-head"><b>${L.title}</b><small>${L.count(items.length)}</small><button>${L.all}</button></div>` + items.map((it, i) => `<div class="sg-item" data-i="${i}"><div class="sg-top"><b>${esc(it.title)}</b><span class="sg-chip">${esc(it.chip)}</span></div><p>${esc(it.desc)}</p><div class="sg-links">${(it.links || [L.links.register, L.links.edit, L.links.del]).map((l, j) => `<span data-l="${j}">${l}</span>`).join('')}</div></div>`).join(''), x, y);
  return { ...toggler(el), item: i => el.querySelector(`.sg-item[data-i="${i}"]`), link: (i, j) => el.querySelector(`.sg-item[data-i="${i}"] [data-l="${j}"]`), allBtn: el.querySelector('.sg-head button') };
}
/** 대화 전체 정리 → 학습 노트 카드(learning_note/card.rs) */
export function learningCard(frame, x, y, { turns, model, requests }) {
  const L = UI.learning;
  const el = floating(frame, 'learn-card', `<h4>${L.title}</h4><p class="lc-dest">${L.dest}</p><div class="lc-box"><div>${L.scope(turns)}</div><div class="muted">${esc(L.route(model, requests))}</div></div><div class="lc-row">${L.settings}</div><div class="lc-row">${L.guide}</div><div class="lc-row">${L.details}</div><div class="lc-btns"><button>${L.cancel}</button><button class="hot">${L.make}</button></div><div class="lc-status"><i></i><span></span></div>`, x, y);
  return { ...toggler(el), make: el.querySelector('.hot'), status(text) { el.classList.add('busy'); el.querySelector('.lc-status span').textContent = text; } };
}
/** 음성 입력 알약(SpeechInput.m): 화면 아래 가운데 */
export function voicePill(frame) {
  const el = floating(frame, 'voice-pill', `<span class="wave">${'<i></i>'.repeat(9)}</span><span class="vt">${UI.voice.listening}</span>`);
  return { ...toggler(el), text(t) { el.querySelector('.vt').textContent = t; el.classList.toggle('busy', t === UI.voice.transcribing); } };
}
export function flash(host, text) {
  const el = h('div', 'flash'); el.textContent = text; host.appendChild(el);
  return toggler(el);
}
/** 링크 입력 */
export function linkPopover(frame, x, y) {
  const el = floating(frame, 'link-pop', `${icon('link')}<span class="ph">${UI.link.placeholder}</span>`, x, y);
  return { ...toggler(el), ph: el.querySelector('.ph'), type(text) { const cs = richChars(text, true); cs.forEach(c => el.appendChild(c)); return cs; } };
}
/** 메뉴 막대(macOS)와 파일 메뉴 */
export function menubar(frame) {
  const bar = h('div', 'menubar', `<span class="apple"></span><span class="app">Stology</span><span data-m="file">파일</span><span>편집</span><span>보기</span><span>윈도우</span><span>도움말</span>`);
  frame.appendChild(bar);
  const file = bar.querySelector('[data-m="file"]');
  const drop = h('div', 'menu-drop file-menu', `<div class="mi" data-mi="new"><span>새 노트</span><small>⌘N</small></div><div class="mi" data-mi="save"><span>저장</span><small>⌘S</small></div><hr><div class="mi" data-mi="export"><span>Markdown 내보내기…</span></div><div class="mi" data-mi="share"><span>${UI.ctx.share}</span></div><div class="mi" data-mi="fix"><span>PDF 저장 문제 해결…</span></div>`);
  frame.appendChild(drop);
  const place = () => { drop.style.left = file.offsetLeft + 'px'; };
  return { bar, file, drop, open() { place(); file.classList.add('open'); drop.classList.add('on'); }, close() { file.classList.remove('open'); drop.classList.remove('on'); }, hot(id) { drop.querySelectorAll('.mi').forEach(m => m.classList.toggle('hot', m.dataset.mi === id)); }, item: id => drop.querySelector(`[data-mi="${id}"]`) };
}
export function sharePopover(frame, x, y, fileName) {
  const el = floating(frame, 'share-pop', `<div class="file">${icon('pdf')}<span>${esc(fileName)}</span></div><div class="hd">공유</div><div class="row"><i></i><span>AirDrop</span></div><div class="row"><i class="b"></i><span>메시지</span></div><div class="row"><i class="c"></i><span>Mail</span></div><div class="row"><i class="d"></i><span>메모</span></div>`, x, y);
  return toggler(el);
}

/* ---------- 구술 면접(interview.rs) ---------- */
export function buildInterview(S, { materials, model = UI.chat.model } = {}) {
  const V = UI.interview, D = S.scenes.interview;
  const el = h('section', 'doc-card interview');
  el.innerHTML = `<header class="iv-head"><div><h2>${V.title}</h2><p class="iv-meta">${esc(V.meta(1, '0:00', model))}</p></div><button class="iv-quit">${V.quit}</button></header>
    <div class="iv-att"><small>${V.attached}</small>${(materials || D.materials).map(m => `<span class="iv-chip">${esc(m)}</span>`).join('')}</div>
    <div class="iv-q"><div class="iv-qhead">${V.first}</div><p class="iv-qtext"></p></div>
    <div class="iv-answer"><div class="iv-field"></div></div>
    <p class="iv-status">${V.hint}</p>
    <div class="iv-btns"><button class="iv-speak">${V.speak}</button><button class="iv-send">${V.send}</button></div>
    <div class="iv-foot"><span class="iv-hist"></span><button class="iv-end">${V.end}</button></div>`;
  const q = sel => el.querySelector(sel);
  return {
    el, quit: q('.iv-quit'), speakBtn: q('.iv-speak'), sendBtn: q('.iv-send'), endBtn: q('.iv-end'), field: q('.iv-field'), qcard: q('.iv-q'),
    meta(n, time) { q('.iv-meta').textContent = V.meta(n, time, model); },
    question(head, text, { typed = false } = {}) { q('.iv-qhead').textContent = head; const p = q('.iv-qtext'); p.replaceChildren(); const cs = richChars(text, typed); cs.forEach(c => p.appendChild(c)); q('.iv-q').classList.remove('wait'); return cs; },
    waiting(text) { q('.iv-q').classList.add('wait'); q('.iv-qtext').textContent = text; },
    answer(text) { const f = q('.iv-field'); f.replaceChildren(); const cs = richChars(text, true); cs.forEach(c => f.appendChild(c)); return cs; },
    clearAnswer() { q('.iv-field').replaceChildren(); },
    status(text) { q('.iv-status').textContent = text; },
    history(text) { q('.iv-hist').textContent = text; },
  };
}
/** 면접 결과 알림 카드(interview_finish.rs): 오른쪽 아래 */
export function finishCard(frame, x, y) {
  const V = UI.interview;
  const el = floating(frame, 'finish-card', `<div class="fc-row"><i class="spin"></i><div><b>${V.working}</b><p>${V.workingDetail}</p></div></div><div class="fc-btns"><button>${V.close}</button><button class="hot">${V.open}</button></div>`, x, y);
  return { ...toggler(el), open: el.querySelector('.hot'), done() { el.classList.add('done'); el.querySelector('b').textContent = V.done; el.querySelector('p').textContent = V.doneDetail; } };
}

/* ---------- 다이어그램 캔버스(⌘⇧D) ---------- */
const DG_ICON = { select: 'select', 'area-select': 'area-select', rect: 'rect', ellipse: 'ellipse', diamond: 'diamond', arrow: 'arrow', pen: 'nib', text: 'text', undo: 'undo', redo: 'redo', trash: 'trash' };
export function buildDiagramEditor(S, { title, spec, width = 420 } = {}) {
  const L = UI.diagram;
  const el = h('section', 'doc-card dg-editor');
  el.innerHTML = `<header class="doc-head"><div class="dh"><h2 class="doc-title">${esc(title ?? S.scenes.note.diagramTitle)}</h2></div><div class="doc-actions"><button class="da dg-cancel">${L.cancel}</button><button class="da dg-done">${L.done}</button></div></header>
    <div class="dg-tools"><div class="toolbar">${L.tools.map(([id, key]) => `<button class="tool${id === 'select' ? ' on' : ''}${id === 'redo' ? ' off' : ''}" data-tool="${id}"${key ? ` title="${key}"` : ''}>${icon(DG_ICON[id])}</button>`).join('')}</div></div>
    <div class="dg-body"><div class="dg-stage"></div>
      <div class="dg-style"><i class="st-ring"></i><small>${L.stroke}</small><i class="st-fill"></i><small>${L.fill}</small><i class="st-text">A</i><small>${L.textColor}</small></div>
      <div class="dg-mini"><i></i></div></div>
    <footer class="doc-foot"><span class="foot-status">${L.status}</span></footer>`;
  const stage = el.querySelector('.dg-stage');
  const fig = diagramFigure(spec ?? S.scenes.note.diagram, { width, shown: false, labels: false });
  fig.el.style.marginTop = '26px';
  stage.appendChild(fig.el);
  return {
    el, stage, fig,
    done: el.querySelector('.dg-done'), cancel: el.querySelector('.dg-cancel'), mini: el.querySelector('.dg-mini'),
    toolbar: { set(id) { el.querySelectorAll('.tool').forEach(b => b.classList.toggle('on', b.dataset.tool === id)); }, button(id) { return el.querySelector(`.tool[data-tool="${id}"]`); } },
    /** 드래그로 그리는 중인 상자의 점선 윤곽 */
    ghost() { const g = h('div', 'dg-ghost'); stage.appendChild(g); return g; },
  };
}

/* ---------- 노트 옆 브라우저(browser.rs) ---------- */
export function buildBrowser(S) {
  const B = UI.browser, D = S.scenes.browser;
  const el = h('section', 'browser');
  el.innerHTML = `<div class="br-tabs"><span class="br-tab on">${icon('globe')}<span class="br-title">${B.newTab}</span>${icon('x')}</span><span class="br-new">${icon('plus')}</span><span class="br-close">${icon('x')}</span></div>
    <div class="br-bar"><span class="br-nav">${icon('back')}</span><span class="br-nav off">${icon('forward')}</span><span class="br-nav">${icon('reload')}</span><div class="br-address"><span class="ph">${B.address}</span><span class="typed"></span></div><span class="br-mode" hidden>${B.original}</span><span class="br-zoom" hidden>125%</span><span class="br-nav">${icon('swap')}</span></div>
    <i class="br-progress"></i>
    <div class="br-view">
      <div class="br-start"><h3>${B.start}</h3><div class="br-search">${icon('search')}<span>${B.address}</span></div><div class="br-tiles">${B.tiles.map(([k, n]) => `<span class="br-tile"><b>${k}</b><small>${n}</small></span>`).join('')}</div><p class="br-keys">${B.zoomKeys}</p></div>
      <article class="br-page"><div class="bp-site">${esc(D.site)}</div><h3>${esc(D.title)}</h3><p>${esc(D.p1)}</p><div class="bp-fig">${orbitFigure(S.scenes.pdf.months)}</div><p>${esc(D.p2)}</p></article>
    </div>`;
  const q = sel => el.querySelector(sel);
  return {
    el, address: q('.br-address'), progress: q('.br-progress'), page: q('.br-page'), zoom: q('.br-zoom'),
    type(text) { q('.br-address .ph').classList.add('off'); const cs = richChars(text, true); cs.forEach(c => q('.br-address .typed').appendChild(c)); return cs; },
    load(p) { q('.br-progress').style.transform = `scaleX(${p})`; q('.br-progress').classList.toggle('on', p > 0 && p < 1); },
    open() { el.classList.add('loaded'); q('.br-title').textContent = D.title; q('.br-address .typed').textContent = D.url; },
    setZoom(pct) { const z = q('.br-zoom'); z.hidden = pct === 100; z.textContent = pct + '%'; q('.br-page').style.setProperty('--zoom', pct / 100); },
    /** 시작 화면·기본 페이지 대신 다른 화면(검색 결과, PDF 읽기 모드)을 띄운다 */
    view(node) { el.classList.add('custom'); q('.br-view').querySelectorAll('.br-custom').forEach(n => n.remove()); node.classList.add('br-custom'); q('.br-view').appendChild(node); },
    /** 주소와 탭 이름을 바꾼다 */
    go(title, url) { q('.br-title').textContent = title; q('.br-address .ph').classList.add('off'); q('.br-address .typed').textContent = url; },
    /** PDF를 읽기 모드로 열면 주소창에 '원본 PDF' 단추가 생긴다(browser.rs pdf_mode) */
    pdfMode(on) { q('.br-mode').hidden = !on; },
    view$: q('.br-view'),
  };
}

/* ---------- 브라우저에서 연 PDF 논문(검색 결과 → 읽기 모드 → 문장별 번역) ---------- */
/** 검색 결과 화면. 결과마다 [사이트, 제목, 설명, PDF 여부] */
export function browserResults(results) {
  const el = h('div', 'br-results');
  el.innerHTML = results.map(([site, title, snip, pdf]) => `<div class="br-result"><div class="bs">${pdf ? '<b>PDF</b>' : ''}${esc(site)}</div><div class="bt">${esc(title)}</div><div class="bd">${esc(snip)}</div></div>`).join('');
  return { el, items: [...el.querySelectorAll('.br-result')] };
}
/**
 * 영어 웹페이지, 또는 PDF 읽기 모드(pdf: browser_pdf.rs reader_html의 머리 — 배지·쪽수·제목·안내) 아래 본문.
 * 첫 문단의 문장마다 글자 span을 만들어 드래그 선택과 문장 뒤 번역 줄(browser_translate.js의 stology-line-tr)을 보여 준다.
 */
export function readerPage(P, { pdf = false } = {}) {
  const B = UI.browser;
  const el = h('article', 'br-reader' + (pdf ? ' pdf' : ''));
  el.innerHTML = pdf
    ? `<header class="rd-head"><div class="rd-meta"><span class="badge">${B.pdfBadge}</span><span>${B.pages(P.pages)}</span></div><h1>${esc(P.title)}</h1><p class="rd-hint">${B.pdfHint}</p></header><h2>${esc(P.h1)}</h2>`
    : `<div class="bp-site">${esc(P.site)}</div><h1>${esc(P.title)}</h1>`;
  const para = h('p', 'rd-p');
  const sentences = P.sentences.map((text, i) => {
    const span = h('span', 'rd-s');
    const chars = richChars(text + (i < P.sentences.length - 1 ? ' ' : ''), false);
    chars.forEach(c => span.appendChild(c));
    para.appendChild(span);
    return { span, chars };
  });
  el.appendChild(para);
  el.appendChild(h('h2', '', esc(P.h2)));
  el.appendChild(h('p', 'rd-p', esc(P.p2)));
  return {
    el, sentences,
    chars: sentences.flatMap(s => s.chars),
    /** 문장 i 뒤에 번역 줄을 넣는다. last면 복사·전체복사·모두 닫기가 보인다 */
    addRow(i, text, { last = false, many = false } = {}) {
      const row = h('span', 'tr-row' + (last ? ' tools-on' : ''));
      row.innerHTML = `<span class="tx">${esc(text)}</span><span class="tools"><i>${B.copy}</i>${last && many ? `<i>${B.copyAll}</i><i>${B.closeAll}</i>` : '<i>×</i>'}</span>`;
      sentences[i].span.after(row);
      requestAnimationFrame(() => row.classList.add('on'));
      return row;
    },
  };
}
/** 영어 문장을 고르면 선택 오른쪽 아래에 뜨는 번역 단추(browser.rs TranslatePill) */
export function translatePill(host) {
  const B = UI.browser;
  const el = h('div', 'tr-pill', `<span class="ic">${icon('translate')}</span><i class="spin"></i><span class="lb">${B.translate}</span>`);
  host.appendChild(el);
  return {
    el,
    show(x, y) { Object.assign(el.style, { left: x + 'px', top: y + 'px' }); el.classList.add('on'); },
    loading(on) { el.classList.toggle('loading', on); el.querySelector('.lb').textContent = on ? B.translating : B.translate; },
    hide() { el.classList.remove('on'); },
  };
}

/* ---------- PDF 필기 요소 ---------- */
export function setHighlight(el, p) { el.style.setProperty('--hl', `${Math.round(p * 100)}%`); }
export function addAnno(layer, cls, x, y, w, hgt) {
  const el = h('div', `anno ${cls}`, '<i class="handle tl"></i><i class="handle tr"></i><i class="handle bl"></i><i class="handle br"></i>');
  Object.assign(el.style, { left: x + 'px', top: y + 'px', width: w + 'px', height: hgt + 'px' });
  layer.appendChild(el);
  return el;
}
export function setRect(el, x, y, w, hgt) { Object.assign(el.style, { left: x + 'px', top: y + 'px', width: Math.max(0, w) + 'px', height: Math.max(0, hgt) + 'px' }); }
export function addNote(layer, x, y, text, { typed = true, width = 170 } = {}) {
  const el = h('div', 'anno note', '<i class="handle tl"></i><i class="handle tr"></i><i class="handle bl"></i><i class="handle br"></i>');
  Object.assign(el.style, { left: x + 'px', top: y + 'px', width: width + 'px' });
  const tx = h('span', 'tx');
  const chars = richChars(text, typed);
  chars.forEach(c => tx.appendChild(c));
  const caret = h('i', 'caret');
  el.appendChild(tx); layer.appendChild(el);
  return { el, tx, chars, caret, caretOn() { tx.appendChild(caret); }, caretOff() { caret.remove(); } };
}
export function addPath(svg, d, { width = 2 } = {}) {
  const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  p.setAttribute('d', d); p.style.strokeWidth = width; svg.appendChild(p);
  const len = p.getTotalLength ? p.getTotalLength() : 300;
  p.style.strokeDasharray = `${len}`; p.style.strokeDashoffset = `${len}`;
  return { el: p, len, draw(pct) { p.style.strokeDashoffset = `${len * (1 - pct)}`; } };
}
export function addMarquee(layer) { const el = h('div', 'marquee'); layer.appendChild(el); return el; }
