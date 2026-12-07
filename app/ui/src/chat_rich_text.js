mermaid.initialize({startOnLoad:false,securityLevel:'strict',theme:'base',fontFamily:'-apple-system, sans-serif',themeVariables:{primaryColor:'#eeeeff',primaryBorderColor:'#9490c8',primaryTextColor:'#292839',lineColor:'#8b88a8'},suppressErrorRendering:true});
const answer = document.getElementById('answer');
let revision = 0;
function measure(){ document.title = 'stology:' + Math.max(24, Math.ceil(answer.getBoundingClientRect().height)); }
new ResizeObserver(measure).observe(answer);
window.presentAnswer = async function(html, finished){
  const current = ++revision;
  answer.innerHTML = html;
  measure();
  if (!finished) return;
  for (const source of Array.from(answer.querySelectorAll('.diagram-source'))) {
    const code = source.textContent;
    const wrapper = document.createElement('section'); wrapper.className='diagram';
    const details = document.createElement('details');
    const summary = document.createElement('summary'); summary.textContent='차트 원문';
    details.append(summary,source.cloneNode(true));
    try {
      const {svg} = await mermaid.render('chart'+current+'x'+Math.random().toString(36).slice(2),code);
      if (current !== revision) return;
      const drawing = document.createElement('div'); drawing.innerHTML=svg;
      wrapper.append(drawing,details); source.replaceWith(wrapper);
    } catch (_) {
      if (current !== revision) return;
      const notice=document.createElement('div'); notice.className='notice'; notice.textContent='차트를 표시하지 못했어요. 원문을 확인해 주세요.';
      details.open=true; wrapper.append(notice,details);source.replaceWith(wrapper);
    }
    measure();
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
