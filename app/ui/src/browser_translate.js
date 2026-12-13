(function () {
  if (window.__stologyTranslateInstalled) return;
  window.__stologyTranslateInstalled = true;

  const HANDLER_NAME = "stologyTranslate";
  const MAX_CHARS = 16000;
  const LINE_TAG = "STOLOGY-LINE-TR";
  const INLINE_WALK_TAGS = new Set([
    "A", "SPAN", "EM", "STRONG", "B", "I", "U", "MARK", "SMALL",
    "SUB", "SUP", "CODE", "CITE", "Q", "ABBR", "TIME", "KBD", "SAMP"
  ]);
  const SKIP_TAGS = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEXTAREA", "INPUT", LINE_TAG]);

  let theme = {
    accent: "#5c66e0",
    accentSoft: "rgba(92, 102, 224, 0.12)",
    accentBorder: "rgba(92, 102, 224, 0.36)",
  };

  let seq = 0;
  let pendingSelection = null;
  let selectionTimer = null;
  let isPointerDown = false;
  let lastPointer = null;
  let reportedActive = false;
  const jobs = new Map();

  function post(payload) {
    try {
      const handler = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers[HANDLER_NAME];
      if (!handler) return false;
      handler.postMessage(JSON.stringify(payload));
      return true;
    } catch (_) {
      return false;
    }
  }

  function applyShadowCss(shadow, css) {
    try {
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(css);
      shadow.adoptedStyleSheets = [sheet];
      return;
    } catch (_) {}
    let style = shadow.querySelector("style[data-stology]");
    if (!style) {
      style = document.createElement("style");
      style.setAttribute("data-stology", "1");
      shadow.prepend(style);
    }
    style.textContent = css;
  }

  function isOwnEvent(e) {
    if (!e) return false;
    if (typeof e.composedPath === "function") {
      const path = e.composedPath();
      for (let i = 0; i < path.length; i++) {
        const node = path[i];
        if (node && node.tagName === LINE_TAG) return true;
      }
    }
    return Boolean(e.target && e.target.tagName === LINE_TAG);
  }

  function isEditableOrOwn(node) {
    let cur = node && node.nodeType === 1 ? node : node && node.parentNode;
    while (cur) {
      if (cur.nodeType === 11 && cur.host) {
        cur = cur.host;
        continue;
      }
      if (cur.nodeType === 1) {
        const tag = cur.tagName;
        if (tag === "INPUT" || tag === "TEXTAREA" || tag === LINE_TAG || cur.isContentEditable) {
          return true;
        }
      }
      cur = cur.parentNode;
    }
    return false;
  }

  function hasEnglishToTranslate(text) {
    const trimmed = text.trim();
    if (trimmed.length < 2 || trimmed.length > MAX_CHARS) return false;
    const latin = (trimmed.match(/[A-Za-z]/g) || []).length;
    if (latin < 2) return false;
    const hangul = (trimmed.match(/[가-힣]/g) || []).length;
    return latin >= hangul || latin >= 12;
  }

  function isDarkSurface(node) {
    let cur = node && node.nodeType === 1 ? node : node && node.parentElement;
    if (!cur) cur = document.body;
    while (cur && cur.nodeType === 1) {
      try {
        const color = getComputedStyle(cur).color;
        const m = color && color.match(/rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/);
        if (m) {
          const lum = (0.299 * +m[1] + 0.587 * +m[2] + 0.114 * +m[3]) / 255;
          return lum > 0.55;
        }
      } catch (_) {}
      cur = cur.parentElement;
    }
    return false;
  }

  function readFontSize(node) {
    let el = node && node.nodeType === 1 ? node : node && node.parentElement;
    if (!el) el = document.body;
    try {
      const sz = parseFloat(getComputedStyle(el).fontSize);
      if (Number.isFinite(sz) && sz >= 11 && sz <= 32) return sz;
    } catch (_) {}
    return 15;
  }

  function lineCss() {
    return `
      :host { all: initial; display: block !important; }
      .row {
        display: flex;
        align-items: baseline;
        justify-content: space-between;
        gap: 8px;
        padding: 1px 0;
        font-family: -apple-system, BlinkMacSystemFont, "Apple SD Gothic Neo", "Malgun Gothic", sans-serif;
        font-size: var(--st-tr-size, 14px);
        font-weight: 400;
        line-height: 1.62;
        color: rgba(42, 50, 76, 0.90);
      }
      .row.dark {
        color: rgba(214, 222, 244, 0.90);
      }
      .text {
        flex: 1 1 auto;
        white-space: pre-wrap;
        word-break: keep-all;
        overflow-wrap: anywhere;
        user-select: text;
        -webkit-user-select: text;
      }
      .loading {
        display: inline-flex;
        align-items: center;
        gap: 7px;
        font-size: 12.5px;
        color: rgba(88, 96, 124, 0.92);
      }
      .row.dark .loading {
        color: rgba(186, 194, 220, 0.92);
      }
      .spinner {
        width: 11px;
        height: 11px;
        border-radius: 50%;
        border: 1.8px solid ${theme.accentBorder};
        border-top-color: ${theme.accent};
        animation: stology-spin 0.75s linear infinite;
        flex: none;
      }
      @keyframes stology-spin {
        to { transform: rotate(360deg); }
      }
      .error {
        flex: 1 1 auto;
        font-size: 12.5px;
        color: #c93434;
        white-space: pre-wrap;
      }
      .row.dark .error {
        color: #ff8b8b;
      }
      .tools {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        flex: none;
        opacity: 0;
        transition: opacity 0.12s ease;
      }
      .row:hover .tools,
      .row:focus-within .tools,
      .row.show-tools .tools {
        opacity: 1;
      }
      button {
        appearance: none;
        border: 0;
        background: transparent;
        color: rgba(102, 110, 138, 0.85);
        font: 500 11px/1 -apple-system, BlinkMacSystemFont, "Apple SD Gothic Neo", sans-serif;
        padding: 3px 5px;
        border-radius: 5px;
        cursor: pointer;
        white-space: nowrap;
      }
      .row.dark button {
        color: rgba(176, 184, 212, 0.85);
      }
      button:hover {
        background: ${theme.accentSoft};
        color: ${theme.accent};
      }
    `;
  }

  function frameViewportOffset() {
    let dx = 0;
    let dy = 0;
    let win = window;
    while (win && win !== win.top) {
      try {
        const fe = win.frameElement;
        if (!fe) break;
        const r = fe.getBoundingClientRect();
        dx += r.left;
        dy += r.top;
        win = win.parent;
      } catch (_) {
        break;
      }
    }
    return { dx, dy };
  }

  function selectionBox(range) {
    let raw = null;
    try {
      const rects = Array.from(range.getClientRects()).filter(function (r) {
        return r.width > 0 || r.height > 0;
      });
      if (rects.length > 0) {
        raw = rects[rects.length - 1];
      } else {
        const rect = range.getBoundingClientRect();
        if (rect && (rect.width > 0 || rect.height > 0)) raw = rect;
      }
    } catch (_) {}
    if (!raw && lastPointer) {
      raw = {
        left: lastPointer.x,
        right: lastPointer.x,
        top: lastPointer.y,
        bottom: lastPointer.y,
      };
    }
    if (!raw) return null;
    const vh = window.innerHeight || document.documentElement.clientHeight || 400;
    if (raw.bottom < -20 || raw.top > vh + 20) return null;
    const off = frameViewportOffset();
    return {
      left: raw.left + off.dx,
      top: raw.top + off.dy,
      right: raw.right + off.dx,
      bottom: raw.bottom + off.dy,
    };
  }

  function activeSelectionInfo() {
    const sel = window.getSelection();
    if (!sel) return null;
    let text = sel.toString() || "";
    let range = !sel.isCollapsed && sel.rangeCount > 0 ? sel.getRangeAt(0) : null;
    if ((!range || !text.trim()) && typeof sel.getComposedRanges === "function") {
      try {
        const composed = sel.getComposedRanges();
        if (composed && composed.length > 0 && !composed[0].collapsed) {
          const sr = composed[0];
          const r = document.createRange();
          r.setStart(sr.startContainer, sr.startOffset);
          r.setEnd(sr.endContainer, sr.endOffset);
          range = r;
          if (!text.trim()) text = r.toString() || "";
        }
      } catch (_) {}
    }
    if (!range || !text.trim()) return null;
    return { text: text.trim(), range };
  }

  function clearReportedSelection() {
    pendingSelection = null;
    if (reportedActive) {
      reportedActive = false;
      post({ type: "clear" });
    }
  }

  function inspectSelection() {
    const info = activeSelectionInfo();
    if (!info) {
      clearReportedSelection();
      return;
    }
    if (isEditableOrOwn(info.range.startContainer) || isEditableOrOwn(info.range.endContainer)) {
      clearReportedSelection();
      return;
    }
    const hasEnglish = hasEnglishToTranslate(info.text);
    const box = hasEnglish ? selectionBox(info.range) : null;
    pendingSelection = { text: info.text, range: info.range.cloneRange() };
    reportedActive = true;
    post({
      type: "selection",
      hasEnglish: Boolean(hasEnglish && box),
      text: info.text,
      rect: box,
    });
  }

  function repositionSelection() {
    if (!pendingSelection || !reportedActive) return;
    const hasEnglish = hasEnglishToTranslate(pendingSelection.text);
    const box = hasEnglish ? selectionBox(pendingSelection.range) : null;
    if (!box) {
      post({ type: "selection", hasEnglish: false, text: pendingSelection.text, rect: null });
      return;
    }
    post({ type: "selection", hasEnglish: true, text: pendingSelection.text, rect: box });
  }

  function makeLineHost(nodeForStyle) {
    const host = document.createElement("stology-line-tr");
    host.style.cssText =
      "display:block!important;visibility:visible!important;opacity:1!important;" +
      "margin:4px 0 11px 0!important;padding:0!important;text-align:left!important;" +
      "text-indent:0!important;font-style:normal!important;font-weight:400!important;" +
      "letter-spacing:normal!important;text-decoration:none!important;";
    const shadow = host.attachShadow({ mode: "open" });
    applyShadowCss(shadow, lineCss());
    const dark = isDarkSurface(nodeForStyle);
    const baseSize = readFontSize(nodeForStyle);
    const row = document.createElement("div");
    row.className = dark ? "row dark" : "row";
    row.style.setProperty("--st-tr-size", Math.max(12.5, Math.round(baseSize * 0.92 * 10) / 10) + "px");
    shadow.appendChild(row);
    return { host, shadow, row };
  }

  function removeHostAndNormalize(host) {
    const parent = host && host.parentNode;
    if (!parent) return;
    parent.removeChild(host);
    try { parent.normalize(); } catch (_) {}
  }

  function isSkippedElement(node) {
    let cur = node && node.nodeType === 1 ? node : node && node.parentElement;
    while (cur) {
      if (SKIP_TAGS.has(cur.tagName)) return true;
      cur = cur.parentElement;
    }
    return false;
  }

  function collectTextSlices(range) {
    const slices = [];
    const root = range.commonAncestorContainer;
    if (root.nodeType === 3) {
      if (!isSkippedElement(root)) {
        const start = range.startOffset;
        const end = range.endOffset;
        if (end > start) {
          slices.push({ node: root, start, end, text: root.nodeValue.slice(start, end) });
        }
      }
      return slices;
    }
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      if (isSkippedElement(node)) continue;
      let intersects = false;
      try { intersects = range.intersectsNode(node); } catch (_) {}
      if (!intersects) continue;
      const len = node.nodeValue ? node.nodeValue.length : 0;
      if (len === 0) continue;
      const start = node === range.startContainer ? range.startOffset : 0;
      const end = node === range.endContainer ? range.endOffset : len;
      if (end > start) {
        slices.push({ node, start, end, text: node.nodeValue.slice(start, end) });
      }
    }
    return slices;
  }

  function buildNormalizedMap(slices) {
    let norm = "";
    const endPositions = [];
    let lastWasSpace = true;
    for (let s = 0; s < slices.length; s++) {
      const slice = slices[s];
      for (let i = 0; i < slice.text.length; i++) {
        const ch = slice.text[i];
        const isSpace = /\s/.test(ch);
        if (isSpace) {
          if (!lastWasSpace) {
            norm += " ";
            endPositions.push({ node: slice.node, offset: slice.start + i + 1 });
            lastWasSpace = true;
          }
        } else {
          norm += ch;
          endPositions.push({ node: slice.node, offset: slice.start + i + 1 });
          lastWasSpace = false;
        }
      }
      // Insert a virtual space boundary between sibling blocks if needed.
      if (s + 1 < slices.length && !lastWasSpace) {
        const nextSlice = slices[s + 1];
        if (slice.node.parentElement !== nextSlice.node.parentElement) {
          const prevPos = endPositions[endPositions.length - 1];
          norm += " ";
          endPositions.push(prevPos);
          lastWasSpace = true;
        }
      }
    }
    while (norm.endsWith(" ")) {
      norm = norm.slice(0, -1);
      endPositions.pop();
    }
    return { norm, endPositions };
  }

  function normText(s) {
    return (s || "").replace(/\s+/g, " ").trim();
  }

  function hasTextAfterInParent(node, parent) {
    let cur = node;
    while (cur && cur !== parent) {
      let sib = cur.nextSibling;
      while (sib) {
        if (sib.tagName !== LINE_TAG && sib.textContent && sib.textContent.trim().length > 0) {
          return true;
        }
        sib = sib.nextSibling;
      }
      cur = cur.parentNode;
    }
    return false;
  }

  function insertHostAtTextOffset(textNode, offset, host) {
    if (!textNode || !textNode.parentNode) return false;
    const value = textNode.nodeValue || "";
    const clamped = Math.max(0, Math.min(offset, value.length));
    const trailing = value.slice(clamped);

    // If at the end of a text node (only whitespace left), walk out of inline wrappers like <a>, <em>, <sup>.
    if (trailing.trim().length === 0) {
      let anchor = textNode;
      while (
        anchor.parentElement &&
        INLINE_WALK_TAGS.has(anchor.parentElement.tagName) &&
        !hasTextAfterInParent(anchor, anchor.parentElement)
      ) {
        anchor = anchor.parentElement;
      }
      if (anchor.parentNode) {
        anchor.parentNode.insertBefore(host, anchor.nextSibling);
        return true;
      }
    }

    // Split right after the sentence (keeping any immediately following whitespace on the right side).
    const after = textNode.splitText(clamped);
    if (after.nodeValue) {
      after.nodeValue = after.nodeValue.replace(/^[ \t]+/, "");
    }
    after.parentNode.insertBefore(host, after);
    return true;
  }

  function insertHostAtRangeEnd(range, host) {
    const slices = collectTextSlices(range);
    if (slices.length > 0) {
      const last = slices[slices.length - 1];
      if (insertHostAtTextOffset(last.node, last.end, host)) return true;
    }
    try {
      const collapsed = range.cloneRange();
      collapsed.collapse(false);
      collapsed.insertNode(host);
      return true;
    } catch (_) {
      return false;
    }
  }

  function removeExistingLinesInRange(range) {
    try {
      const root = range.commonAncestorContainer.nodeType === 1
        ? range.commonAncestorContainer
        : range.commonAncestorContainer.parentElement;
      if (!root) return;
      const existing = Array.from(root.querySelectorAll("stology-line-tr"));
      existing.forEach(function (el) {
        try {
          if (range.intersectsNode(el)) removeHostAndNormalize(el);
        } catch (_) {}
      });
    } catch (_) {}
  }

  function findSentenceEndPositions(range, lines) {
    const slices = collectTextSlices(range);
    if (slices.length === 0) return [];
    const { norm, endPositions } = buildNormalizedMap(slices);
    const fallbackPos = endPositions.length > 0 ? endPositions[endPositions.length - 1] : null;
    const placements = [];
    let cursor = 0;

    for (let i = 0; i < lines.length; i++) {
      const target = normText(lines[i].source);
      let pos = null;
      if (target) {
        let idx = norm.indexOf(target, cursor);
        if (idx === -1) {
          // Case-insensitive fallback
          idx = norm.toLowerCase().indexOf(target.toLowerCase(), cursor);
        }
        if (idx !== -1) {
          const endIdx = Math.min(idx + target.length - 1, endPositions.length - 1);
          pos = endPositions[endIdx];
          cursor = endIdx + 1;
        } else if (target.length > 16) {
          // Tail-substring fallback in case minor punctuation differed
          const tail = target.slice(-Math.min(24, target.length));
          const tidx = norm.indexOf(tail, cursor);
          if (tidx !== -1) {
            const endIdx = Math.min(tidx + tail.length - 1, endPositions.length - 1);
            pos = endPositions[endIdx];
            cursor = endIdx + 1;
          }
        }
      }
      placements.push({
        pos: pos || fallbackPos,
        translation: lines[i].translation.trim(),
      });
    }
    return placements;
  }

  function createTranslationRow(translation, nodeForStyle, groupHosts, isLast, fullTranslation) {
    const { host, row } = makeLineHost(nodeForStyle);
    const textEl = document.createElement("span");
    textEl.className = "text";
    textEl.textContent = translation;

    const tools = document.createElement("span");
    tools.className = "tools";

    const copyBtn = document.createElement("button");
    copyBtn.type = "button";
    copyBtn.textContent = "복사";
    copyBtn.addEventListener("click", function (e) {
      e.preventDefault();
      e.stopPropagation();
      post({ type: "copy", text: translation });
      copyBtn.textContent = "복사됨";
      setTimeout(function () { copyBtn.textContent = "복사"; }, 1200);
    });
    tools.appendChild(copyBtn);

    if (isLast && groupHosts.length > 1) {
      const copyAllBtn = document.createElement("button");
      copyAllBtn.type = "button";
      copyAllBtn.textContent = "전체복사";
      copyAllBtn.addEventListener("click", function (e) {
        e.preventDefault();
        e.stopPropagation();
        post({ type: "copy", text: fullTranslation });
        copyAllBtn.textContent = "복사됨";
        setTimeout(function () { copyAllBtn.textContent = "전체복사"; }, 1200);
      });
      tools.appendChild(copyAllBtn);
    }

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.textContent = groupHosts.length > 1 && isLast ? "모두 닫기" : "×";
    closeBtn.title = groupHosts.length > 1 && isLast ? "이 번역 모두 닫기" : "이 줄 번역 닫기";
    closeBtn.addEventListener("click", function (e) {
      e.preventDefault();
      e.stopPropagation();
      if (groupHosts.length > 1 && isLast) {
        groupHosts.slice().forEach(removeHostAndNormalize);
      } else {
        removeHostAndNormalize(host);
      }
    });
    tools.appendChild(closeBtn);

    row.append(textEl, tools);
    return host;
  }

  function insertStatusHost(range, host) {
    let el = range.endContainer;
    if (el && el.nodeType !== 1) el = el.parentElement;
    while (el && el !== document.body && el !== document.documentElement && INLINE_WALK_TAGS.has(el.tagName)) {
      el = el.parentElement;
    }
    if (el && el !== document.body && el !== document.documentElement && el.parentNode) {
      el.insertAdjacentElement("afterend", host);
      return true;
    }
    return insertHostAtRangeEnd(range, host);
  }

  function renderLoading(state, reqId) {
    state.reqId = reqId;
    if (state.statusHost) {
      removeHostAndNormalize(state.statusHost);
      state.statusHost = null;
    }
  }

  function renderError(state, message) {
    if (state.statusHost) removeHostAndNormalize(state.statusHost);
    const { host, row } = makeLineHost(state.range.endContainer);
    row.classList.add("show-tools");

    const err = document.createElement("span");
    err.className = "error";
    err.textContent = message || "번역하지 못했어요";

    const tools = document.createElement("span");
    tools.className = "tools";
    const retryBtn = document.createElement("button");
    retryBtn.type = "button";
    retryBtn.textContent = "다시 시도";
    retryBtn.addEventListener("click", function (e) {
      e.preventDefault();
      e.stopPropagation();
      dispatchRequest(state);
    });
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.textContent = "닫기";
    closeBtn.addEventListener("click", function (e) {
      e.preventDefault();
      e.stopPropagation();
      removeHostAndNormalize(host);
    });
    tools.append(retryBtn, closeBtn);

    row.append(err, tools);
    insertStatusHost(state.range, host);
    state.statusHost = host;
  }

  function renderDone(state, payload) {
    if (state.statusHost) {
      removeHostAndNormalize(state.statusHost);
      state.statusHost = null;
    }
    const isObj = payload && typeof payload === "object";
    const lines = isObj && Array.isArray(payload.lines)
      ? payload.lines.filter(function (item) {
          return item && typeof item.source === "string" && typeof item.translation === "string" &&
            item.source.trim() && item.translation.trim();
        })
      : [];
    const fullTranslation = isObj && typeof payload.translation === "string" && payload.translation.trim()
      ? payload.translation.trim()
      : (typeof payload === "string" ? payload : lines.map(function (l) { return l.translation.trim(); }).join("\n"));

    if (lines.length === 0) {
      if (!fullTranslation) return;
      const group = [];
      const host = createTranslationRow(fullTranslation, state.range.endContainer, group, true, fullTranslation);
      group.push(host);
      insertHostAtRangeEnd(state.range, host);
      return;
    }

    const placements = findSentenceEndPositions(state.range, lines);
    if (placements.length === 0) {
      const group = [];
      const host = createTranslationRow(fullTranslation, state.range.endContainer, group, true, fullTranslation);
      group.push(host);
      insertHostAtRangeEnd(state.range, host);
      return;
    }

    const group = new Array(placements.length);
    // Build hosts first so every close button knows the full group.
    for (let i = 0; i < placements.length; i++) {
      const styleNode = (placements[i].pos && placements[i].pos.node) || state.range.endContainer;
      group[i] = createTranslationRow(
        placements[i].translation,
        styleNode,
        group,
        i === placements.length - 1,
        fullTranslation
      );
    }

    // Insert in reverse order so splitting a text node never shifts earlier offsets in the same node.
    for (let i = placements.length - 1; i >= 0; i--) {
      const pos = placements[i].pos;
      if (pos && pos.node && pos.node.isConnected) {
        insertHostAtTextOffset(pos.node, pos.offset, group[i]);
      } else {
        insertHostAtRangeEnd(state.range, group[i]);
      }
    }
  }

  function dispatchRequest(state) {
    const reqId = "tr-" + (++seq);
    jobs.set(reqId, state);
    renderLoading(state, reqId);
    const ok = post({
      type: "translate",
      id: reqId,
      text: state.text,
      title: document.title || "",
      url: location.href || "",
    });
    if (!ok) {
      jobs.delete(reqId);
      renderError(state, "번역 기능을 사용할 수 없어요");
    }
    return reqId;
  }

  function startTranslation(text, range) {
    const cloned = range.cloneRange();
    removeExistingLinesInRange(cloned);
    const state = { text, range: cloned, statusHost: null, reqId: null };
    return dispatchRequest(state);
  }

  function scheduleInspect(delay) {
    clearTimeout(selectionTimer);
    selectionTimer = setTimeout(inspectSelection, typeof delay === "number" ? delay : 30);
  }

  function onPointerDown(e) {
    if (isOwnEvent(e)) return;
    if (e && e.button === 2) return;
    isPointerDown = true;
    clearReportedSelection();
  }

  function onPointerUp(e) {
    if (isOwnEvent(e)) return;
    isPointerDown = false;
    if (e && typeof e.clientX === "number" && typeof e.clientY === "number") {
      lastPointer = { x: e.clientX, y: e.clientY };
    }
    scheduleInspect(30);
  }

  window.addEventListener("pointerdown", onPointerDown, true);
  window.addEventListener("mousedown", onPointerDown, true);
  window.addEventListener("pointerup", onPointerUp, true);
  window.addEventListener("mouseup", onPointerUp, true);
  window.addEventListener("mousemove", function (e) {
    if (isPointerDown && typeof e.clientX === "number" && typeof e.clientY === "number") {
      lastPointer = { x: e.clientX, y: e.clientY };
    }
  }, true);
  window.addEventListener("blur", function () {
    isPointerDown = false;
  });

  window.addEventListener("keyup", function (e) {
    if (e.key === "Escape") {
      clearReportedSelection();
      return;
    }
    if (e.shiftKey) scheduleInspect(40);
  }, true);

  document.addEventListener("selectionchange", function () {
    const info = activeSelectionInfo();
    if (!info) {
      clearReportedSelection();
      return;
    }
    scheduleInspect(isPointerDown ? 240 : 80);
  });

  window.addEventListener("scroll", repositionSelection, true);
  window.addEventListener("resize", repositionSelection);

  window.__stologyTranslateStart = function () {
    const snap = pendingSelection || activeSelectionInfo();
    if (!snap || !hasEnglishToTranslate(snap.text)) return null;
    clearReportedSelection();
    return startTranslation(snap.text, snap.range);
  };

  window.__stologyTranslateResolve = function (id, payload, _label) {
    const state = jobs.get(id);
    if (!state) return;
    jobs.delete(id);
    renderDone(state, payload);
  };

  window.__stologyTranslateReject = function (id, error) {
    const state = jobs.get(id);
    if (!state) return;
    jobs.delete(id);
    renderError(state, error);
  };

  window.__stologyTranslateTheme = function (next) {
    if (!next || typeof next !== "object") return;
    theme = Object.assign({}, theme, next);
    document.querySelectorAll("stology-line-tr").forEach(function (host) {
      if (host.shadowRoot) applyShadowCss(host.shadowRoot, lineCss());
    });
  };
})();
