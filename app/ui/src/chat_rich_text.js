const answer = document.getElementById('answer');
let revision = 0;
let mermaidReady = false;
window.initMermaid = function(){
  if (mermaidReady || typeof mermaid === 'undefined') return;
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: 'strict',
    theme: 'base',
    fontFamily: '-apple-system, sans-serif',
    themeVariables: {
      primaryColor: '#eeeeff',
      primaryBorderColor: '#9490c8',
      primaryTextColor: '#292839',
      lineColor: '#8b88a8'
    },
    suppressErrorRendering: true
  });
  mermaidReady = true;
};
function measure(){ document.title = 'stology:' + Math.max(24, Math.ceil(answer.getBoundingClientRect().height)); }
new ResizeObserver(measure).observe(answer);
// 복사는 앱에 맡긴다(chat_rich_text.rs). 글은 그대로, 그림은 앱이 화면 그대로 찍어 담는다.
const copyToApp = message => window.webkit?.messageHandlers?.answerCopy?.postMessage(JSON.stringify(message));
function copyButton(label, copy){
  const button = document.createElement('button');
  button.type = 'button'; button.className = 'copy'; button.textContent = label;
  let reset = 0;
  button.addEventListener('mousedown', e => e.preventDefault());
  button.addEventListener('click', e => {
    e.preventDefault();
    copy();
    button.textContent = '복사됨'; button.classList.add('done');
    clearTimeout(reset);
    reset = setTimeout(() => { button.textContent = label; button.classList.remove('done'); }, 1200);
  });
  return button;
}
function addCodeCopy(root){
  for (const block of root.querySelectorAll('.code')) {
    if (block.querySelector(':scope > button.copy')) continue;
    const code = block.querySelector('pre code');
    if (code) block.append(copyButton('복사', () => copyToApp({code: code.textContent, info: block.dataset.info || ''})));
  }
}
// 그림 영역(차트와 그 둘레 여백)만 찍는다. 아래 단추 줄과 원문은 담지 않는다.
function diagramActions(wrapper, code){
  const actions = document.createElement('div'); actions.className = 'diagram-actions';
  actions.append(
    copyButton('이미지 복사', () => {
      // 단추 줄과 원문 줄은 그림 아래 여백 다음에 시작한다. 그 위까지만 담는다.
      const box = wrapper.getBoundingClientRect();
      const below = Math.min(actions.getBoundingClientRect().top, wrapper.querySelector('details')?.getBoundingClientRect().top ?? Infinity);
      copyToApp({image: {x: box.left, y: box.top, width: box.width, height: below - box.top}});
    }),
    copyButton('원문 복사', () => copyToApp({code, info: 'mermaid'})),
  );
  return actions;
}
async function renderDiagrams(current){
  if (typeof mermaid === 'undefined') return;
  window.initMermaid();
  for (const source of Array.from(answer.querySelectorAll('.diagram-source'))) {
    const code = source.textContent;
    const wrapper = document.createElement('section'); wrapper.className = 'diagram';
    const details = document.createElement('details');
    const summary = document.createElement('summary'); summary.textContent = '차트 원문';
    details.append(summary, source.cloneNode(true));
    try {
      const {svg} = await mermaid.render('chart' + current + 'x' + Math.random().toString(36).slice(2), code);
      if (current !== revision) return;
      const drawing = document.createElement('div'); drawing.innerHTML = svg;
      wrapper.append(drawing, diagramActions(wrapper, code), details); source.replaceWith(wrapper);
    } catch (_) {
      if (current !== revision) return;
      const notice = document.createElement('div'); notice.className = 'notice'; notice.textContent = '차트를 표시하지 못했어요. 원문을 확인해 주세요.';
      details.open = true; wrapper.append(notice, details); source.replaceWith(wrapper);
    }
    measure();
  }
}
window.patchAnswer = async function(committedCount, tailHtml, finished){
  const current = ++revision;
  while (answer.children.length > committedCount) {
    answer.lastElementChild.remove();
  }
  if (tailHtml) {
    const tpl = document.createElement('template');
    tpl.innerHTML = tailHtml;
    addCodeCopy(tpl.content);
    answer.appendChild(tpl.content);
  }
  measure();
  if (finished) await renderDiagrams(current);
};
window.presentAnswer = async function(html, finished){
  const current = ++revision;
  answer.innerHTML = html;
  addCodeCopy(answer);
  measure();
  if (finished) await renderDiagrams(current);
};
window.renderMermaid = async function(id, code, maxWidth){
  const current = ++revision;
  window.initMermaid();
  answer.innerHTML = '';
  const host = document.createElement('div');
  host.className = 'diagram-render';
  host.style.maxWidth = Math.max(200, maxWidth) + 'px';
  answer.appendChild(host);
  try {
    if (typeof mermaid === 'undefined') throw new Error('mermaid unavailable');
    const {svg} = await mermaid.render('chart' + current + 'x' + id, code);
    if (current !== revision) return;
    host.innerHTML = svg;
    const svgEl = host.querySelector('svg');
    if (svgEl) {
      svgEl.style.maxWidth = '100%';
      svgEl.style.height = 'auto';
      svgEl.style.display = 'block';
    }
    void host.getBoundingClientRect();
    setTimeout(() => {
      if (current !== revision) return;
      void host.getBoundingClientRect();
      setTimeout(() => {
        if (current !== revision) return;
        const box = host.getBoundingClientRect();
        copyToApp({
          diagram_ready: {
            id,
            ok: box.width >= 1 && box.height >= 1,
            x: Math.max(0, box.left),
            y: Math.max(0, box.top),
            width: Math.ceil(box.width),
            height: Math.ceil(box.height)
          }
        });
      }, 16);
    }, 0);
  } catch (_) {
    if (current !== revision) return;
    answer.innerHTML = '';
    copyToApp({diagram_ready: {id, ok: false}});
  }
};
// The view itself never navigates. A click on a link in the answer text becomes a
// navigation request, which the app refuses and hands to the browser
// (chat_rich_text.rs). Links embedded in diagram labels do nothing.
const answerLink = node => { const a = node.closest('a.link'); return a && !a.closest('.diagram') ? a : null; };
document.addEventListener('click', e => { if (e.target.closest('a') && !answerLink(e.target)) e.preventDefault(); });
// A streaming answer is redrawn while the pointer is down, and a press whose link
// was replaced before the release produces no click. Releasing in place on the
// redrawn link with the same address clicks it.
let pressed = null;
document.addEventListener('mousedown', e => {
  const a = e.button === 0 ? answerLink(e.target) : null;
  pressed = a && {link: a, x: e.clientX, y: e.clientY};
});
document.addEventListener('mouseup', e => {
  const was = pressed, a = e.button === 0 ? answerLink(e.target) : null;
  pressed = null;
  if (was && a && !was.link.isConnected && a.href === was.link.href && Math.abs(e.clientX - was.x) < 4 && Math.abs(e.clientY - was.y) < 4) a.click();
});
measure();
