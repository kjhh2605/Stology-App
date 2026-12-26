// 노트의 두 사진 장면. 브라우저 카메라·파일·네트워크를 사용하지 않는다.
import '../photo-scenes.css';
import { buildApp, esc, h, icon, makeLine } from './frames.js';
import { clickOn, focusAt, menuPick, moveTo, typeLine, typeSpeed } from './kit.js';

function photoApp({ root, S, reduced, kind }, heading) {
  return buildApp(root, {
    S, reduced, kind, panel: { mode: 'materials', selected: 'note' },
    doc: { blocks: [{ kind: 'h2', text: heading }, { text: S.scenes.photo.task }] },
  });
}

// 서울에서 남중하는 태양을 기준으로 같은 막대와 두 그림자를 그린다.
function shadows(P) {
  const panel = (summer, label) => {
    const [x, y, base, tip] = summer ? [82, 39, 101, 114] : [31, 91, 78, 172];
    return `<g transform="translate(${summer ? 0 : 224} 0)">
      <rect width="216" height="236" rx="12" fill="${summer ? '#e1f4ff' : '#e8ecfb'}"/>
      <path d="M0 142 Q38 112 84 139 T164 131 L184 116 L216 136 V177 H0Z" fill="${summer ? '#a8dcc6' : '#c6d3ef'}"/>
      <path d="M0 152 Q37 133 81 149 T162 143 Q194 136 216 145 V187 H0Z" fill="${summer ? '#64b99a' : '#9aafd6'}"/>
      <path d="M0 163H216V187H0Z" fill="${summer ? '#9cd9ab' : '#dde7fa'}"/>
      <path d="M${x} ${y} L${tip} 169" stroke="#de8a12" stroke-width="2.5" stroke-dasharray="5 4"/>
      <g transform="translate(${x} ${y})" stroke="#f3a12b" stroke-linecap="round">
        <path d="M0 -17V-22 M0 17V22 M-17 0H-22 M17 0H22 M12 12L16 16 M-12 12L-16 16 M12 -12L16 -16 M-12 -12L-16 -16" stroke-width="3"/>
        <circle r="12" fill="#ffca4a" stroke-width="2"/>
      </g>
      <path d="M${base} 169H${tip}" stroke="#303c72" stroke-width="7" stroke-linecap="round"/>
      <path d="M${base} 117V169" stroke="#814724" stroke-width="7" stroke-linecap="round"/>
      <text x="108" y="220" text-anchor="middle" fill="#253451" font-size="23" font-weight="700">${esc(label)}</text>
    </g>`;
  };
  return `<svg class="ph-shadows" viewBox="0 0 440 236">${panel(true, P.summer)}${panel(false, P.winter)}</svg>`;
}

/** Finder의 PNG를 놓고 크기를 맞춘 뒤 가운데를 끌어 오른쪽에 배치한다. */
export function noteImage(ctx) {
  const { S, tl, lang } = ctx, P = S.scenes.photo;
  const app = photoApp(ctx, P.heading), { doc, pointer } = app;
  const picture = h('div', 'ph-picture', shadows(P));
  const handles = h('span', 'ph-handles', '<i></i>'.repeat(8));
  const side = makeLine({ text: P.side, typed: true });
  const row = h('div', 'ph-row');
  picture.appendChild(handles);
  row.append(picture, side.el);
  row.hidden = true;
  doc.flow.appendChild(row);

  // 파일 미리보기는 포인터와 함께 움직인다.
  const file = h('div', 'ph-file', `${shadows(P)}<span>${esc(P.file)}</span>`);
  pointer.el.appendChild(file);
  const target = doc.lines[1].el;
  const start = app.C(target, .72, 2.6);
  focusAt(app, tl, 0, doc.flow, 20);
  pointer.jump(tl, 0, start);
  pointer.show(tl, 220);
  let t = pointer.drag(tl, 420, start, app.C(target, .3), 1150);
  tl.at(t, () => { file.remove(); row.hidden = false; app.focus(row, 16); });
  t = clickOn(app, tl, t + 400, picture, { onClick: () => handles.classList.add('on') });

  // 마우스와 손잡이가 같은 비율로 움직인다. 폭과 높이는 드래그 시작 때만 읽는다.
  const corner = app.C(handles.lastElementChild);
  t = moveTo(app, tl, t + 200, handles.lastElementChild);
  const resize = (at, from, to, duration) => pointer.drag(tl, at, corner, () => {
    const [x, y] = corner();
    return [x + to - from, y + (to - from) * 236 / 440];
  }, duration, p => { picture.style.width = `${from + (to - from) * p}px`; });
  t = resize(t + 120, 280, 384, 670);
  t = resize(t + 200, 384, 246, 780);
  t = moveTo(app, tl, t + 200, picture);
  let offset;
  t = pointer.drag(tl, t + 120, app.C(picture), () => {
    const [x, y] = app.C(picture)();
    offset = row.clientWidth - picture.offsetWidth;
    return [x + offset, y];
  }, 900, p => {
    picture.style.transform = p === 1 ? '' : `translateX(${p * offset}px)`;
    row.classList.toggle('right', p === 1);
  });
  // 동작 줄이기에서는 정지 화면에도 크기 조절 손잡이를 남긴다.
  t = clickOn(app, tl, t + 220, side.el, { fx: .12, onClick: () => handles.classList.toggle('on', ctx.reduced) });
  pointer.hide(tl, t);
  t = typeLine(tl, t, side, typeSpeed(lang));
  tl.at(t + 350, () => side.caretOff());
  return { hold: 2000 };
}

// 꾸밈용 도형 세 개와 임의의 무늬. URL이나 스캔 가능한 QR 데이터가 없다.
function sampleCode(P) {
  const corner = (x, y) => `<path fill-rule="evenodd" transform="translate(${x} ${y})" d="M0 0h7v7H0z M1 1h5v5H1z M2 2h3v3H2z"/>`;
  return `<div class="ph-code"><svg viewBox="0 0 25 25" fill="currentColor" shape-rendering="crispEdges">
    ${corner(0, 0)}${corner(18, 0)}${corner(0, 18)}
    <path d="M8 0h2v2H8z M11 0h1v5h2v2h-4V4H8V3h3z M14 0h3v3h-2V1h-1z M15 5h2v4h-1V7h-1z M8 6h1v3H8z M1 8h5v2H3v2H0v-1h1z M0 14h2v3H0z M3 15h3v2H3z M21 8h4v1h-2v2h-2z M23 12h2v4h-1v-2h-1z M8 16h2v3H8z M11 17h5v2h-1v1h-2v-2h-2z M8 20h4v2h-1v3H9v-4H8z M13 21h3v3h2v1h-5z M17 17h5v5h-5z M23 17h2v3h-2z M23 21h2v4h-2z M19 23h3v1h-3z"/>
  </svg><b>${esc(P.example)}</b></div>`;
}

// 같은 관찰 일지가 휴대폰 카메라와 보낸 사진 목록, 노트에 나타난다.
function notebook(P) {
  return `<div class="ph-notebook"><div><b>${esc(P.heading)}</b>${shadows(P)}</div></div>`;
}

/** 노트 우클릭 → QR 안내 → 휴대폰 웹 페이지와 카메라 → 쓰던 줄 아래에 사진. */
export function notePhone(ctx) {
  const { S, tl } = ctx, P = S.scenes.photo;
  const app = photoApp(ctx, P.field), { doc, pointer } = app;
  const line = doc.lines[1];
  line.caretOn();
  const action = '휴대폰으로 사진 촬영';
  const qr = h('div', 'ph-popup', `<header>${action}${icon('x')}</header>${sampleCode(P)}
    <b>휴대폰 카메라로 QR을 찍어 주세요</b>
    <p>촬영한 사진이 쓰고 있는 줄 아래에 들어갑니다. 휴대폰이 Mac과 같은 Wi-Fi에 있어야 합니다.</p>`);
  const device = h('div', 'ph-device', `<div class="ph-screen">
    <div class="ph-camera">${sampleCode(P)}${notebook(P)}<i class="ph-focus"></i><i class="ph-shutter"></i></div>
    <div class="ph-send"><b>Stology 노트로 사진 보내기</b>
      <p>촬영하면 Mac에서 쓰고 있는 노트에 바로 들어갑니다. 이 화면을 열어 두면 계속 보낼 수 있습니다.</p>
      <div class="ph-shoot">사진 촬영</div><div class="ph-album">앨범에서 선택</div>
      <div class="ph-receipt">${notebook(P)}<span>보내는 중…</span></div>
    </div></div>`);
  const received = h('div', 'ph-received', notebook(P));
  qr.hidden = device.hidden = received.hidden = true;
  app.center.appendChild(qr);
  app.panel.el.appendChild(device);
  doc.flow.appendChild(received);
  const phone = device.querySelector('.ph-screen');
  const tap = (time, selector) => {
    const button = phone.querySelector(selector);
    tl.at(time, () => button.classList.add('pressed'));
    tl.at(time + 220, () => button.classList.remove('pressed'));
  };
  // 좁은 화면에서도 QR을 보여 주는 쪽과 스캔하는 쪽이 함께 보이게 한다.
  const together = el => {
    const a = app.R(el), b = app.R(phone), y = Math.min(a.y, b.y);
    app.cam.focus({ x: a.x, y, w: b.x + b.w - a.x, h: Math.max(a.y + a.h, b.y + b.h) - y });
  };
  focusAt(app, tl, 0, doc.flow, 10);
  const t = menuPick(app, tl, 240, line.el, [
    { label: '코드 블록' }, { label: '표' }, { label: '다이어그램' }, '-', { id: 'phone', label: action },
  ], 'phone', { linger: 530 });
  pointer.hide(tl, t);
  tl.at(t, () => { qr.hidden = device.hidden = false; together(qr); });
  tl.at(t + 1750, () => {
    qr.hidden = true;
    phone.classList.add('web');
    doc.setFoot('휴대폰이 연결됐어요 · 촬영한 사진이 이 노트에 들어갑니다');
    app.focus(phone, 12);
  });
  tap(t + 3060, '.ph-shoot');
  tl.at(t + 3280, () => { phone.classList.remove('web'); phone.classList.add('shooting'); });
  tap(t + 4370, '.ph-shutter');
  tl.at(t + 4590, () => { phone.classList.add('web', 'sent'); together(doc.flow); });
  tl.at(t + 5380, () => {
    received.hidden = false;
    phone.querySelector('.ph-receipt span').textContent = '노트에 추가됨';
    doc.setFoot('휴대폰 사진을 노트에 넣었어요');
    together(doc.flow);
  });
  return { hold: 2500 };
}
