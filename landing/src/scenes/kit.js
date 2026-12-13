// 장면들이 함께 쓰는 작은 도구. 포인터를 요소로 옮겨 누르기, 글자 입력, 좁은 화면 카메라 맞추기.
import { typeChars } from './runtime.js';
import { contextMenu } from './frames.js';
import { UI } from './ui-labels.js';

/** 글자 하나를 치는 간격(ms). 한글은 조합 때문에 조금 느리게 */
export const typeSpeed = lang => (lang === 'ko' ? 64 : 36);

/** 요소(또는 요소를 돌려주는 함수)의 비율 위치를 프레임 좌표로. 움직이는 순간에 읽는다 */
export const spot = (app, el, fx = .5, fy = .5) => () => {
  const node = typeof el === 'function' ? el() : el;
  const r = app.R(node);
  return [r.x + r.w * fx, r.y + r.h * fy];
};

/** 포인터를 보이게 하고 요소로 옮긴다 */
export function moveTo(app, tl, t, el, { dur = 480, fx = .5, fy = .5 } = {}) {
  app.pointer.show(tl, t);
  return app.pointer.moveTo(tl, t, spot(app, el, fx, fy), dur);
}
/** 요소로 옮겨 누른다. onClick은 누르는 순간 실행 */
export function clickOn(app, tl, t, el, { dur = 480, fx = .5, fy = .5, onClick, hover } = {}) {
  t = moveTo(app, tl, t, el, { dur, fx, fy });
  if (hover) tl.at(t - 60, () => hover(true));
  t = app.pointer.click(tl, t + 90);
  if (onClick) tl.at(t - 40, onClick);
  if (hover) tl.at(t + 220, () => hover(false));
  return t + 120;
}
/** 좁은 화면에서 카메라가 볼 곳 */
export const focusAt = (app, tl, t, el, pad = 10) => tl.at(t, () => app.focus(typeof el === 'function' ? el() : el, pad));

/** 줄(makeLine)에 글자를 친다. 커서를 줄 끝에 두고 시작해 마지막에 남긴다 */
export function typeLine(tl, t, line, speed, { from = 0, to = line.chars.length, caret = true } = {}) {
  if (caret) tl.at(t, () => line.caretOn());
  return typeChars(tl, t + 120, line.chars.slice(from, to), speed);
}
/** 여러 줄에 차례로 친다. 줄을 옮길 때 커서도 옮긴다 */
export function typeLines(tl, t, lines, speed, gap = 160) {
  lines.forEach((line, i) => {
    tl.at(t, () => { lines[i - 1]?.caretOff(); line.caretOn(); });
    t = typeChars(tl, t + 60, line.chars, speed) + gap;
  });
  return t;
}
/** 글자 span 배열을 차례로 보이게(입력창·메모 등) */
export const typeSpans = (tl, t, chars, speed) => typeChars(tl, t, chars, speed);

/** 앱 답변처럼 글자를 몇 개씩 묶어 흘려 보낸다 */
export function stream(tl, t, chars, { chunk = 3, every = 34 } = {}) {
  for (let i = 0; i < chars.length; i += chunk) {
    const part = chars.slice(i, i + chunk);
    tl.at(t, () => part.forEach(c => c.classList.add('on')));
    t += every;
  }
  return t;
}

/** 코드 줄에 색을 입힌다(code_highlight.rs처럼 언어별): 키워드·문자열·숫자·주석·호출 */
const PY = /(#.*$)|("[^"]*"|'[^']*')|\b(for|in|if|else|def|return|import|from|while|and|or|not)\b|\b(\d+(?:\.\d+)?)\b|\b(print|range|len)\b/g;
export function colorCode(line) {
  const text = line.text;
  const cls = new Array([...text].length).fill('');
  // 글자 인덱스는 코드 포인트 기준. 데모 코드는 BMP 문자만 쓴다.
  let m;
  PY.lastIndex = 0;
  while ((m = PY.exec(text))) {
    const kind = m[1] ? 'tk-com' : m[2] ? 'tk-str' : m[3] ? 'tk-kw' : m[4] ? 'tk-num' : 'tk-fn';
    for (let i = m.index; i < m.index + m[0].length; i++) cls[i] = kind;
  }
  line.chars.forEach((c, i) => { if (cls[i]) c.classList.add(cls[i]); });
}

/* ---------- 자료 우클릭 메뉴(document_tree.rs 순서) ---------- */
export const docMenu = kind => [
  { id: 'explain', label: UI.ctx.explain }, '-',
  { id: 'analyze', label: UI.ctx.analyze }, { id: 'reorganize', label: UI.ctx.reorganize },
  ...(kind === 'pptx' ? [{ id: 'annotate', label: UI.ctx.pptxAnnotate }, { id: 'convert', label: UI.ctx.pptxConvert }] : []),
  { id: 'rename', label: UI.ctx.rename }, { id: 'finder', label: UI.ctx.finder }, { id: 'delete', label: UI.del },
];
export const folderMenu = n => [
  { id: 'explain', label: `${UI.ctx.explain} (${n}개)` }, '-',
  { id: 'rename', label: UI.ctx.renameFolder }, { id: 'new-note', label: UI.ctx.newNote }, { id: 'new-folder', label: UI.ctx.newFolder }, { id: 'finder', label: UI.ctx.finder },
];
/**
 * 줄을 우클릭해 메뉴를 열고 항목을 누른다. 메뉴는 포인터 오른쪽 아래에 뜨고, 프레임을 넘으면 왼쪽으로 뒤집힌다.
 * onPick은 항목을 누르는 순간 실행. 반환값은 메뉴가 닫힌 시각
 */
export function menuPick(app, tl, t, row, items, id, { onOpen, onPick, linger = 260 } = {}) {
  let menu;
  t = clickOn(app, tl, t, row, { dur: 560, fx: .42, onClick: onOpen });
  tl.at(t - 70, () => {
    const [x, y] = app.pointer.pos;
    menu = contextMenu(app.frame, x + 3, y + 3, items);
    const w = menu.el.offsetWidth, H = menu.el.offsetHeight, fw = app.frame.offsetWidth, fh = app.frame.offsetHeight;
    if (x + 3 + w > fw - 6) menu.el.style.left = Math.max(6, x - w - 3) + 'px';
    if (y + 3 + H > fh - 6) menu.el.style.top = Math.max(6, y - H - 3) + 'px';
    menu.el.style.transformOrigin = x + 3 + w > fw - 6 ? '100% 0' : '0 0';
    menu.show();
  });
  t = clickOn(app, tl, t + linger, () => menu.item(id), { dur: 420, fx: .3, hover: on => menu.hot(on ? id : null) });
  tl.at(t - 40, () => { menu.hide(); onPick?.(); });
  return t;
}
