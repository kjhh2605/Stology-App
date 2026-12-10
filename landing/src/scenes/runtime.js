// 장면 런타임. requestAnimationFrame 타임라인 하나가 단계를 시각 순서대로 실행한다.
// 화면 밖·백그라운드에서는 멈추고, 동작 줄이기에서는 최종 상태를 바로 보여 준다.
export const easeInOut = t => (t < .5 ? 2 * t * t : -1 + (4 - 2 * t) * t);
export const easeOut = t => 1 - Math.pow(1 - t, 3);
export const linear = t => t;

export class Timeline {
  constructor() { this.steps = []; this.end = 0; }
  /** 즉시 실행 단계 */
  at(t, fn) { this.steps.push({ t, fn }); this.end = Math.max(this.end, t); return t; }
  /** t부터 dur 동안 fn(p) 호출. 마지막에 반드시 p=1로 호출된다 */
  during(t, dur, fn, ease = easeInOut) { this.steps.push({ t, dur, fn, ease }); this.end = Math.max(this.end, t + dur); return t + dur; }
  /** 아무 일도 없이 시간만 보낸다 */
  wait(t, dur) { this.end = Math.max(this.end, t + dur); return t + dur; }
}

const reduceQuery = typeof matchMedia === 'function' ? matchMedia('(prefers-reduced-motion: reduce)') : { matches: false, addEventListener() {}, removeEventListener() {} };
export const prefersReduced = () => reduceQuery.matches;

/**
 * createPlayer(host, build, options)
 * build({ root, tl, reduced, strings }) 는 root 안에 프레임 DOM을 만들고 tl에 단계를 예약한다.
 * 반환값 { hold, gap } 으로 마지막 유지 시간과 반복 사이 간격을 조정한다.
 * options.onCycle()      한 바퀴를 마치면 호출된다. true를 돌려주면 다시 반복하지 않는다(다음 장으로 넘길 때).
 * options.onProgress(p)  재생 중 0~1 진행률
 * options.paused         true면 사용자가 멈춘 상태로 시작한다
 */
export function createPlayer(host, build, options = {}) {
  const root = document.createElement('div');
  root.className = 'scene-root';
  host.replaceChildren(root);
  let tl, steps, instantIndex, actives, total, gap, start = 0, elapsedAtPause = 0, raf = 0, running = false, destroyed = false;
  let visible = false, pageVisible = !document.hidden, userPaused = !!options.paused, lastProgress = -1;
  const reduced = () => reduceQuery.matches || options.reduced === true;

  function buildOnce() {
    tl = new Timeline();
    (root._cleanup || []).forEach(fn => fn());
    root._cleanup = [];
    root.replaceChildren();
    const info = build({ root, tl, reduced: reduced(), strings: options.strings }) || {};
    total = tl.end + (info.hold ?? 1600);
    gap = info.gap ?? 900;
    // 같은 시각이면 즉시 단계가 먼저, 그 안에서는 예약한 순서대로(정렬은 안정적이다)
    steps = tl.steps.slice().sort((a, b) => a.t - b.t || (a.dur ? 1 : 0) - (b.dur ? 1 : 0));
    instantIndex = 0; actives = new Set();
    if (options.onBuild) options.onBuild(root);
  }
  // 한 단계가 실패해도 장면 전체가 멈추지 않게 한다(오류는 콘솔에 남긴다)
  function run(step, p) {
    try { step.dur ? step.fn(p) : step.fn(); } catch (err) { console.error('[scene]', err); }
  }
  function finishAll() {
    // 동작 줄이기: 모든 단계를 순서대로 끝 상태로 적용한다.
    for (const step of steps) run(step, 1);
    report(1);
  }
  function report(p) {
    if (!options.onProgress) return;
    const q = Math.round(p * 400) / 400;
    if (q !== lastProgress) { lastProgress = q; options.onProgress(q); }
  }
  function frame(now) {
    raf = 0;
    if (!running) return;
    const elapsed = now - start;
    while (instantIndex < steps.length && steps[instantIndex].t <= elapsed) {
      const step = steps[instantIndex++];
      if (step.dur) { actives.add(step); } else run(step);
    }
    for (const step of actives) {
      const p = Math.min(1, (elapsed - step.t) / step.dur);
      run(step, step.ease(p));
      if (p >= 1) actives.delete(step);
    }
    report(Math.min(1, elapsed / (total + gap)));
    if (elapsed >= total + gap) {
      if (options.onCycle && options.onCycle() === true) { running = false; return; }
      restart(now); return;
    }
    raf = requestAnimationFrame(frame);
  }
  function restart(now) {
    buildOnce();
    start = now ?? performance.now();
    elapsedAtPause = 0;
    raf = requestAnimationFrame(frame);
  }
  function play() {
    if (destroyed || running || userPaused) return;
    if (reduced()) return;
    running = true;
    start = performance.now() - elapsedAtPause;
    if (!raf) raf = requestAnimationFrame(frame);
  }
  function pause() {
    if (!running) return;
    running = false;
    elapsedAtPause = performance.now() - start;
    if (raf) cancelAnimationFrame(raf); raf = 0;
  }
  function sync() { (visible && pageVisible) ? play() : pause(); }
  const observer = new IntersectionObserver(entries => { visible = entries.some(e => e.isIntersecting); sync(); }, { threshold: .05 });
  observer.observe(host);
  const onVisibility = () => { pageVisible = !document.hidden; sync(); };
  document.addEventListener('visibilitychange', onVisibility);
  const onReduce = () => { pause(); elapsedAtPause = 0; buildOnce(); if (reduced()) finishAll(); else sync(); };
  reduceQuery.addEventListener('change', onReduce);
  buildOnce();
  if (reduced()) finishAll();
  return {
    root,
    /** 사용자가 멈춤·재생을 고른다 */
    setPaused(on) { userPaused = on; if (on) pause(); else sync(); },
    get paused() { return userPaused; },
    /** 처음부터 다시 */
    replay() { pause(); elapsedAtPause = 0; buildOnce(); if (reduced()) finishAll(); else sync(); },
    destroy() { destroyed = true; pause(); observer.disconnect(); document.removeEventListener('visibilitychange', onVisibility); reduceQuery.removeEventListener('change', onReduce); (root._cleanup || []).forEach(fn => fn()); root.remove(); },
  };
}

/* ---------- 장면 도구 ---------- */

/** 글자 단위 입력. chars는 span 배열 */
export function typeChars(tl, t, chars, speed) {
  chars.forEach((ch, i) => tl.at(t + i * speed, () => { ch.classList.add('on'); }));
  return t + chars.length * speed;
}
/** 선택 영역이 왼쪽에서 오른쪽으로 늘어난다 */
export function sweepSelect(tl, t, chars, from, to, dur = 350) {
  return tl.during(t, dur, p => {
    const count = Math.round(p * (to - from));
    for (let i = from; i < to; i++) chars[i].classList.toggle('sel', i < from + count);
  }, easeOut);
}
export function clearSelect(chars) { chars.forEach(ch => ch.classList.remove('sel')); }
export function markRange(chars, from, to, cls, on = true) { for (let i = from; i < to; i++) chars[i].classList.toggle(cls, on); }

/** 키캡 토스트. 자막 대신 키를 누르는 순간 보여 준다 */
export function createKeyToast(frame, { reduced = false } = {}) {
  const el = document.createElement('div');
  el.className = 'key-toast';
  el.setAttribute('aria-hidden', 'true');
  frame.appendChild(el);
  const render = keys => { el.innerHTML = keys.map(k => `<kbd>${k}</kbd>`).join(''); };
  return {
    el,
    show(keys) { render(keys); el.classList.add('show'); el.classList.remove('pulse'); void el.offsetWidth; el.classList.add('pulse'); },
    pulse(keys) { this.show(keys); },
    hide() { if (reduced) return; el.classList.remove('show'); },
    /** 타임라인에 표시·숨김을 함께 예약한다. 반환값은 숨김 시각 */
    key(tl, t, keys, hold = 900) { tl.at(t, () => this.show(keys)); tl.at(t + hold, () => this.hide()); return t + hold; },
  };
}

/** 포인터(macOS 화살표). 프레임 좌표계(설계 픽셀)로 움직인다 */
export function createPointer(frame, x = 40, y = 40) {
  const el = document.createElement('div');
  el.className = 'scene-pointer';
  el.innerHTML = '<svg viewBox="0 0 20 24" width="20" height="24" aria-hidden="true"><path d="M3 2l14 11-6 .6 3.6 7.4-2.6 1.2-3.5-7.5L3 19z" fill="#fff" stroke="#1d1e30" stroke-width="1.4" stroke-linejoin="round"/></svg><i class="ring"></i>';
  frame.appendChild(el);
  let cx = x, cy = y;
  const place = () => { el.style.transform = `translate(${cx}px,${cy}px)`; };
  place();
  const resolve = v => (typeof v === 'function' ? v() : v);
  return {
    el,
    get pos() { return [cx, cy]; },
    /** 목표는 숫자 쌍 또는 [x,y]를 돌려주는 함수. 함수면 움직이는 순간에 위치를 읽는다 */
    moveTo(tl, t, target, dur = 420) {
      let sx, sy, tx, ty;
      return tl.during(t, dur, p => {
        if (sx === undefined) { sx = cx; sy = cy; [tx, ty] = resolve(target); }
        cx = sx + (tx - sx) * p; cy = sy + (ty - sy) * p; place();
      });
    },
    jump(tl, t, target) { return tl.at(t, () => { [cx, cy] = resolve(target); place(); }); },
    click(tl, t) { tl.at(t, () => { el.classList.remove('click'); void el.offsetWidth; el.classList.add('click'); }); return t + 160; },
    down(tl, t) { tl.at(t, () => el.classList.add('down')); return t; },
    up(tl, t) { tl.at(t, () => el.classList.remove('down')); return t; },
    hide(tl, t) { tl.at(t, () => el.classList.add('hidden')); return t; },
    show(tl, t) { tl.at(t, () => el.classList.remove('hidden')); return t; },
    /** 드래그: 포인터가 움직이는 동안 onProgress(p, x, y) 호출 */
    drag(tl, t, from, to, dur, onProgress) {
      this.down(tl, t);
      let a, b;
      tl.during(t, dur, p => { if (!a) { a = resolve(from); b = resolve(to); } cx = a[0] + (b[0] - a[0]) * p; cy = a[1] + (b[1] - a[1]) * p; place(); onProgress?.(p, cx, cy); }, easeInOut);
      this.up(tl, t + dur);
      return t + dur;
    },
  };
}

/**
 * 프레임을 컨테이너 폭에 맞춰 축소한다. 글이 다시 흐르지 않도록 transform만 쓴다.
 * 좁은 화면(폭 < narrow)에서는 focus(rect)로 장면이 보여 주는 곳을 확대해 따라간다(카메라).
 */
export function fitFrame(wrap, frame, width, height, { narrow = 620, maxZoom = 2.3 } = {}) {
  wrap.style.setProperty('--frame-w', width + 'px');
  wrap.style.setProperty('--frame-h', height + 'px');
  wrap.style.aspectRatio = `${width} / ${height}`;
  let focus = null;
  const apply = () => {
    const W = wrap.clientWidth || width, s0 = W / width, H = height * s0;
    let s = s0, tx = 0, ty = 0;
    const cam = !!focus && W < narrow;
    wrap.classList.toggle('cam', cam);
    if (cam) {
      const pad = 10;
      s = Math.max(s0, Math.min(s0 * maxZoom, W / (focus.w + pad * 2), H / (focus.h + pad * 2)));
      tx = Math.min(0, Math.max(W - width * s, W / 2 - (focus.x + focus.w / 2) * s));
      ty = Math.min(0, Math.max(H - height * s, H / 2 - (focus.y + focus.h / 2) * s));
    }
    frame.style.transform = `translate(${tx.toFixed(2)}px,${ty.toFixed(2)}px) scale(${s.toFixed(5)})`;
    wrap.dataset.scale = s.toFixed(4);
  };
  apply();
  const ro = new ResizeObserver(apply);
  ro.observe(wrap);
  return {
    stop: () => ro.disconnect(),
    /** rect는 설계 좌표 {x,y,w,h} 또는 null(전체) */
    focus(rect) { focus = rect; apply(); },
    get narrow() { return (wrap.clientWidth || width) < narrow; },
  };
}

/** 요소의 위치를 프레임 설계 좌표로 돌려준다(scale·이동 보정) */
export function rectIn(frame, el) {
  const f = frame.getBoundingClientRect(), r = el.getBoundingClientRect();
  const s = f.width / frame.offsetWidth || 1;
  return { x: (r.left - f.left) / s, y: (r.top - f.top) / s, w: r.width / s, h: r.height / s };
}
/** 요소 가운데(또는 비율 위치)를 프레임 좌표로. 포인터 목표로 쓴다 */
export const centerOf = (frame, el, fx = .5, fy = .5) => () => { const r = rectIn(frame, el); return [r.x + r.w * fx, r.y + r.h * fy]; };
