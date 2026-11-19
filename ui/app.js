const ROW = 22;
const PAGE = 80;

const $ = (id) => document.getElementById(id);
const pattern = $("pattern");
const exclude = $("exclude");
const find = $("find");
const findCount = $("find-count");
const regexBox = $("regex");
const invertBox = $("invert");
const caseBox = $("case");
const numbersBox = $("numbers");
const beforeBox = $("before");
const afterBox = $("after");
const indentBox = $("indent");
const tabsEl = $("tabs");
const errorEl = $("error");
const emptyEl = $("empty");
const scroller = $("scroller");
const canvas = $("canvas");
const statusEl = $("status");
const ime = $("ime");
const caretEl = document.createElement("div");
caretEl.id = "caret";
caretEl.hidden = true;

const measure = document.createElement("canvas").getContext("2d");
measure.font = "15px Consolas, 'Microsoft YaHei UI', sans-serif";

const state = {
  view: { tabs: [], active: null, fileName: "", matched: 0, shown: 0, error: "", elapsedMs: null },
  shown: 0,
  lines: new Map(),
  caret: { row: 0, ch: 0 },
  anchor: null,
  drag: false,
  caseTouched: false,
  findTotal: 0,
  findAt: null,
  findHit: null,
  findPending: false,
  maxWidth: 0,
  composing: false,
  wrap: new Map(),
};

let fetchGen = 0;
let findGen = 0;
let excludeTimer = 0;

function tauri() {
  return window.__TAURI__;
}

async function invoke(name, args) {
  return tauri().core.invoke(name, args || {});
}

function showError(text) {
  errorEl.hidden = !text;
  errorEl.textContent = text || "";
}

function activeId() {
  return state.view.active;
}

function charsOf(text) {
  return Array.from(text || "");
}

function textWidth(text) {
  return measure.measureText(text || "").width;
}

function orderedRange() {
  const head = state.caret;
  const anchor = state.anchor || head;
  if (anchor.row < head.row || (anchor.row === head.row && anchor.ch <= head.ch)) {
    return [anchor, head];
  }
  return [head, anchor];
}

function hasSelection() {
  const anchor = state.anchor || state.caret;
  return anchor.row !== state.caret.row || anchor.ch !== state.caret.ch;
}

function selectionOn(row, length) {
  if (!hasSelection()) return null;
  const [start, end] = orderedRange();
  if (row < start.row || row > end.row) return null;
  const from = row === start.row ? Math.min(start.ch, length) : 0;
  const to = row === end.row ? Math.min(end.ch, length) : length;
  return from === to ? null : [from, to];
}

function renderTabs() {
  tabsEl.replaceChildren();
  for (const tab of state.view.tabs) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "tab" + (tab.active ? " active" : "");
    button.title = tab.title;
    const label = document.createElement("span");
    label.textContent = tab.title;
    const close = document.createElement("span");
    close.className = "x";
    close.textContent = "×";
    close.addEventListener("click", (event) => {
      event.stopPropagation();
      closeTab(tab.id);
    });
    button.append(label, close);
    button.addEventListener("click", () => activate(tab.id));
    tabsEl.append(button);
  }
  const add = document.createElement("button");
  add.type = "button";
  add.className = "add";
  add.textContent = "+";
  add.title = "空白页";
  add.addEventListener("click", () => blankTab());
  tabsEl.append(add);
}

function renderStatus() {
  if (!activeId()) {
    statusEl.textContent = "未打开文件";
    return;
  }
  const view = state.view;
  const parts = [];
  if (view.fileName) parts.push(view.fileName);
  parts.push("保留 " + view.matched);
  parts.push("显示 " + view.shown);
  if (find.value) {
    if (state.findPending && state.findAt == null) parts.push("高亮统计中…");
    else if (state.findAt) parts.push("高亮 " + state.findAt + "/" + state.findTotal);
    else parts.push("高亮 " + state.findTotal + " 处");
  }
  const tab = state.view.tabs.find((item) => item.active);
  if (view.elapsedMs && tab && !tab.origin) parts.push(view.elapsedMs + " ms");
  statusEl.textContent = parts.join("    ");
  if (!find.value) findCount.textContent = "";
  else if (state.findPending && state.findAt == null) findCount.textContent = "…";
  else if (state.findAt) findCount.textContent = state.findAt + "/" + state.findTotal;
  else findCount.textContent = state.findTotal ? state.findTotal + " 处" : "0/0";
}

function applyView(view) {
  state.view = view;
  showError(view.error || "");
  const open = Boolean(view.active);
  emptyEl.hidden = open;
  scroller.classList.toggle("open", open);
  renderTabs();
  renderStatus();
}

function resetViewPort() {
  state.caret = { row: 0, ch: 0 };
  state.anchor = null;
  state.lines.clear();
  state.wrap.clear();
  state.maxWidth = 0;
  state.findAt = null;
  state.findHit = null;
  scroller.scrollTop = 0;
  scroller.scrollLeft = 0;
}

function lineHeight(index) {
  return state.wrap.get(index) || ROW;
}

function rowTop(index) {
  let extra = 0;
  for (const [row, height] of state.wrap) {
    if (row < index) extra += height - ROW;
  }
  return index * ROW + extra;
}

function contentHeight() {
  let extra = 0;
  for (const height of state.wrap.values()) extra += height - ROW;
  return state.shown * ROW + extra;
}

function rowIndexAt(y) {
  const count = state.shown;
  if (count <= 0) return 0;
  let lo = 0;
  let hi = count;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (rowTop(mid) <= y) lo = mid + 1;
    else hi = mid;
  }
  return clamp(lo - 1, 0, count - 1);
}

async function refreshLines() {
  const id = activeId();
  const gen = ++fetchGen;
  if (!id) {
    state.shown = 0;
    state.lines.clear();
    paint();
    return;
  }
  const first = rowIndexAt(scroller.scrollTop);
  const visible = Math.ceil(scroller.clientHeight / ROW) + 8;
  const start = Math.max(0, first - 4);
  const limit = Math.min(PAGE, Math.max(visible, 40));
  const page = await invoke("lines", {
    id,
    start,
    limit,
    find: find.value,
    caseSensitive: caseBox.checked,
  });
  if (gen !== fetchGen) return;
  state.shown = Number(page.shown);
  state.lines.clear();
  for (const line of page.lines) state.lines.set(line.index, line);
  paint();
}

function paint() {
  canvas.replaceChildren();
  canvas.style.width = "100%";
  const first = rowIndexAt(scroller.scrollTop);
  const viewRows = Math.max(1, Math.ceil(scroller.clientHeight / ROW));
  const last = first + viewRows + 4;
  for (const line of state.lines.values()) {
    if (line.index < first - 2 || line.index > last) continue;
    const row = document.createElement("div");
    row.className = "row" + (line.indent ? " indent" : "");
    row.dataset.index = String(line.index);
    row.style.top = rowTop(line.index) + "px";
    if (numbersBox.checked) {
      const num = document.createElement("span");
      num.className = "num";
      num.textContent = String(line.number).padStart(5, " ");
      row.append(num);
    }
    const text = document.createElement("span");
    text.className = "text";
    text.append(...segments(line));
    row.append(text);
    canvas.append(row);
  }
  let changed = false;
  for (const row of canvas.querySelectorAll(".row")) {
    const index = Number(row.dataset.index);
    const height = Math.max(ROW, row.offsetHeight);
    const previous = lineHeight(index);
    if (Math.abs(height - previous) > 1) {
      if (height <= ROW + 1) state.wrap.delete(index);
      else state.wrap.set(index, height);
      changed = true;
    }
  }
  if (changed) {
    for (const row of canvas.querySelectorAll(".row")) {
      row.style.top = rowTop(Number(row.dataset.index)) + "px";
    }
  }
  canvas.style.height = contentHeight() + "px";
  canvas.append(caretEl);
  placeIme();
  renderStatus();
}

function segments(line) {
  const chars = charsOf(line.text);
  const length = chars.length;
  const points = new Set([0, length]);
  for (const range of line.filter.concat(line.find)) {
    points.add(clamp(range[0], 0, length));
    points.add(clamp(range[1], 0, length));
  }
  const current = state.findHit && state.findHit.row === line.index ? [state.findHit.ch, state.findHit.end] : null;
  if (current) {
    points.add(clamp(current[0], 0, length));
    points.add(clamp(current[1], 0, length));
  }
  const selected = selectionOn(line.index, length);
  if (selected) {
    points.add(selected[0]);
    points.add(selected[1]);
  }
  const cuts = Array.from(points).sort((a, b) => a - b);
  const nodes = [];
  for (let i = 0; i < cuts.length - 1; i++) {
    const from = cuts[i];
    const to = cuts[i + 1];
    if (from === to) continue;
    const inside = (range) => from >= range[0] && to <= range[1];
    const classes = [];
    if (line.filter.some(inside)) classes.push("filter");
    if (line.find.some(inside)) classes.push("find");
    if (current && from >= current[0] && to <= current[1]) classes.push("current");
    if (selected && from >= selected[0] && to <= selected[1]) classes.push("selected");
    const piece = chars.slice(from, to).join("");
    if (classes.length) {
      const mark = document.createElement("mark");
      mark.className = classes.join(" ");
      mark.textContent = piece;
      nodes.push(mark);
    } else {
      nodes.push(document.createTextNode(piece));
    }
  }
  if (line.clipped) nodes.push(document.createTextNode(" …"));
  if (!nodes.length) nodes.push(document.createTextNode(""));
  return nodes;
}

function clamp(value, min, max) {
  return Math.max(min, Math.min(max, value));
}

function textEl(row) {
  return canvas.querySelector(`.row[data-index="${row}"] .text`);
}

function charRect(el, ch) {
  if (!el) return null;
  const range = document.createRange();
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  let seen = 0;
  let last = null;
  let node = walker.nextNode();
  while (node) {
    const content = node.textContent || "";
    if (content === " …") break;
    const parts = Array.from(content);
    last = node;
    if (seen + parts.length >= ch) {
      const utf16 = parts.slice(0, ch - seen).join("").length;
      range.setStart(node, Math.min(utf16, content.length));
      range.collapse(true);
      const rects = range.getClientRects();
      return rects.length ? rects[0] : range.getBoundingClientRect();
    }
    seen += parts.length;
    node = walker.nextNode();
  }
  if (last) {
    range.setStart(last, (last.textContent || "").length);
    range.collapse(true);
    const rects = range.getClientRects();
    if (rects.length) return rects[0];
  }
  return el.getBoundingClientRect();
}

function caretClientRect() {
  const rect = charRect(textEl(state.caret.row), state.caret.ch);
  if (rect && (rect.height || rect.width || rect.top)) return rect;
  const rowEl = canvas.querySelector(`.row[data-index="${state.caret.row}"]`);
  return rowEl ? rowEl.getBoundingClientRect() : null;
}

function placeCaret() {
  const visible = Boolean(activeId()) && state.shown > 0 && !hasSelection() && !state.composing && document.activeElement === ime;
  caretEl.hidden = !visible;
  if (!visible) return;
  const rect = caretClientRect();
  const host = canvas.getBoundingClientRect();
  if (!rect) {
    caretEl.style.left = "0px";
    caretEl.style.top = rowTop(state.caret.row) + "px";
    return;
  }
  caretEl.style.left = rect.left - host.left + "px";
  caretEl.style.top = rect.top - host.top + "px";
}

function placeIme() {
  placeCaret();
  if (!activeId() || document.activeElement !== ime) return;
  const rect = caretClientRect();
  if (!rect) return;
  ime.style.left = rect.left + "px";
  ime.style.top = rect.top + "px";
}

function focusEditor() {
  if (!activeId()) return;
  ime.focus();
  placeIme();
}

async function present(view) {
  resetViewPort();
  applyView(view);
  state.findTotal = 0;
  state.findAt = null;
  state.findHit = null;
  await refreshLines();
  recount();
  focusEditor();
}

async function openPath(path) {
  await present(await invoke("open_path", { path }));
}

async function pickFile() {
  const view = await invoke("pick_file");
  if (view.active !== state.view.active || view.fileName !== state.view.fileName) {
    resetViewPort();
  }
  applyView(view);
  await refreshLines();
  recount();
  focusEditor();
}

async function blankTab() {
  const view = await invoke("blank_tab");
  resetViewPort();
  applyView(view);
  await refreshLines();
  focusEditor();
}

async function closeTab(id) {
  const view = await invoke("close_tab", { id });
  resetViewPort();
  applyView(view);
  await refreshLines();
  recount();
}

async function activate(id) {
  if (id === activeId()) return;
  const view = await invoke("activate", { id });
  resetViewPort();
  applyView(view);
  await refreshLines();
  recount();
  focusEditor();
}

function contextCount(input) {
  const value = Math.round(Number(input.value));
  if (!Number.isFinite(value)) return 0;
  return clamp(value, 0, 10000);
}

async function submitSearch() {
  if (!activeId() || !pattern.value) return;
  const view = await invoke("search", {
    input: {
      pattern: pattern.value,
      regex: regexBox.checked,
      invert: invertBox.checked,
      caseSensitive: caseBox.checked,
      before: contextCount(beforeBox),
      after: contextCount(afterBox),
      indent: indentBox.checked,
      exclude: exclude.value,
    },
  });
  resetViewPort();
  applyView(view);
  await refreshLines();
  recount();
  focusEditor();
}

async function applyExclude() {
  const id = activeId();
  if (!id) return;
  const view = await invoke("exclude", {
    id,
    text: exclude.value,
    caseSensitive: caseBox.checked,
  });
  applyView(view);
  state.caret = { row: 0, ch: 0 };
  state.anchor = null;
  state.wrap.clear();
  state.findAt = null;
  state.findHit = null;
  scroller.scrollTop = 0;
  await refreshLines();
  recount();
}

function scheduleExclude() {
  clearTimeout(excludeTimer);
  excludeTimer = setTimeout(() => {
    applyExclude().catch((err) => showError(String(err)));
  }, 120);
}

async function recount() {
  const gen = ++findGen;
  const id = activeId();
  if (!id || !find.value) {
    state.findPending = false;
    state.findTotal = 0;
    state.findAt = null;
    state.findHit = null;
    renderStatus();
    return;
  }
  state.findPending = true;
  renderStatus();
  const total = await invoke("find_count", {
    id,
    find: find.value,
    caseSensitive: caseBox.checked,
  });
  if (gen !== findGen) return;
  state.findTotal = Number(total);
  state.findPending = false;
  if (!state.findTotal || (state.findAt && state.findAt > state.findTotal)) {
    state.findAt = null;
    state.findHit = null;
  }
  renderStatus();
}

function scheduleFind() {
  clearTimeout(scheduleFind.timer);
  scheduleFind.timer = setTimeout(() => {
    refreshLines().catch((err) => showError(String(err)));
    recount().catch((err) => showError(String(err)));
  }, 120);
}

async function jump(forward) {
  const id = activeId();
  if (!id || !find.value) {
    state.findAt = null;
    state.findHit = null;
    state.findTotal = 0;
    renderStatus();
    return;
  }
  const continuing = state.findHit && state.caret.row === state.findHit.row && state.caret.ch === state.findHit.ch;
  const fromRow = continuing ? state.findHit.row : state.caret.row;
  const fromCh = continuing ? state.findHit.ch : state.caret.ch;
  const hit = await invoke("find_jump", {
    id,
    find: find.value,
    caseSensitive: caseBox.checked,
    fromRow,
    fromCh,
    forward,
    inclusive: !continuing,
  });
  if (!hit) {
    state.findAt = null;
    state.findHit = null;
    state.findTotal = 0;
    renderStatus();
    return;
  }
  state.caret = { row: hit.row, ch: hit.ch };
  state.anchor = null;
  state.findHit = { row: hit.row, ch: hit.ch, end: hit.end };
  state.findAt = hit.index;
  state.findTotal = hit.total;
  scroller.scrollTop = rowTop(hit.row);
  await refreshLines();
  reveal(hit.row);
  const box = caretClientRect();
  const stayInFind = document.activeElement === find;
  if (box) {
    const host = scroller.getBoundingClientRect();
    if (box.top < host.top) scroller.scrollTop -= host.top - box.top;
    else if (box.bottom > host.bottom) scroller.scrollTop += box.bottom - host.bottom;
  }
  if (stayInFind) find.focus();
  else focusEditor();
}

function selectedQuery() {
  if (!hasSelection()) return "";
  const [start, end] = orderedRange();
  if (start.row !== end.row) return "";
  const line = state.lines.get(start.row);
  if (!line) return "";
  const text = charsOf(line.text).slice(start.ch, end.ch).join("");
  return text.length > 200 ? "" : text;
}

async function openFind() {
  if (!activeId()) {
    find.focus();
    find.select();
    return;
  }
  const already = document.activeElement === find;
  if (!already) {
    const selected = selectedQuery();
    if (selected) {
      const [start] = orderedRange();
      find.value = selected;
      state.caret = { row: start.row, ch: start.ch };
      state.anchor = null;
    }
    state.findAt = null;
    state.findHit = null;
    find.focus();
    find.select();
  }
  await jump(true);
}

async function editRange(start, end, insert) {
  const id = activeId();
  if (!id) return;
  const caret = await invoke("edit", {
    id,
    startLine: start.row,
    startCh: start.ch,
    endLine: end.row,
    endCh: end.ch,
    insert,
  });
  applyView(caret.view);
  state.caret = { row: caret.line, ch: caret.ch };
  state.anchor = null;
  state.wrap.clear();
  state.findAt = null;
  state.findHit = null;
  await refreshLines();
  reveal(state.caret.row);
  focusEditor();
}

async function insertText(text) {
  if (!text) return;
  if (!activeId()) {
    await blankTab();
  }
  const [start, end] = hasSelection() ? orderedRange() : [state.caret, state.caret];
  await editRange(start, end, text);
}

async function copySelection() {
  if (!hasSelection() || !activeId()) return;
  const [start, end] = orderedRange();
  await invoke("copy_selection", {
    id: activeId(),
    startLine: start.row,
    startCh: start.ch,
    endLine: end.row,
    endCh: end.ch,
  });
}

async function pasteText() {
  const text = await invoke("read_clipboard");
  await insertText(text);
}

function lineLength(row) {
  const line = state.lines.get(row);
  return line ? charsOf(line.text).length : 0;
}

function moveCaret(row, ch, extend) {
  row = clamp(row, 0, Math.max(0, state.shown - 1));
  ch = Math.max(0, ch);
  if (extend && !state.anchor) state.anchor = { ...state.caret };
  if (!extend) state.anchor = null;
  state.caret = { row, ch: Math.min(ch, Math.max(lineLength(row), ch)) };
  if (!state.lines.has(row)) state.caret.ch = ch;
  reveal(row);
  paint();
}

function reveal(row) {
  const top = rowTop(row);
  const bottom = top + lineHeight(row);
  if (top < scroller.scrollTop) scroller.scrollTop = top;
  const viewBottom = scroller.scrollTop + scroller.clientHeight;
  if (bottom > viewBottom) scroller.scrollTop = bottom - scroller.clientHeight;
}

function wordAt(row, ch) {
  const chars = charsOf(state.lines.get(row)?.text || "");
  if (!chars.length) return [0, 0];
  const isWord = (item) => /[\p{L}\p{N}_]/u.test(item);
  let index = clamp(ch, 0, chars.length);
  if (index === chars.length) index -= 1;
  const word = isWord(chars[index]);
  let from = index;
  let to = index + 1;
  while (from > 0 && isWord(chars[from - 1]) === word) from -= 1;
  while (to < chars.length && isWord(chars[to]) === word) to += 1;
  return [from, to];
}

function rowFromEvent(event) {
  const host = document.elementFromPoint(event.clientX, event.clientY);
  const rowEl = host && host.closest ? host.closest(".row") : null;
  if (rowEl && rowEl.dataset.index != null) {
    return clamp(Number(rowEl.dataset.index), 0, Math.max(0, state.shown - 1));
  }
  const rect = scroller.getBoundingClientRect();
  const y = event.clientY - rect.top + scroller.scrollTop;
  return rowIndexAt(y);
}

function charOffsetAtPoint(el, x, y) {
  if (!el || !document.caretRangeFromPoint) return null;
  const range = document.caretRangeFromPoint(x, y);
  if (!range || !el.contains(range.startContainer)) return null;
  const probe = document.createRange();
  if (range.startContainer.nodeType === Node.TEXT_NODE && range.startContainer.textContent === " …") {
    probe.setStart(el, 0);
    probe.setEndBefore(range.startContainer);
  } else {
    probe.setStart(el, 0);
    probe.setEnd(range.startContainer, range.startOffset);
  }
  return Array.from(probe.toString()).length;
}

function chFromEvent(event, row) {
  const line = state.lines.get(row);
  if (!line) return 0;
  const host = document.elementFromPoint(event.clientX, event.clientY);
  const rowEl = host && host.closest ? host.closest(".row") : null;
  const el = rowEl && Number(rowEl.dataset.index) === row ? rowEl.querySelector(".text") : textEl(row);
  const at = charOffsetAtPoint(el, event.clientX, event.clientY);
  if (at == null) return 0;
  return Math.min(at, charsOf(line.text).length);
}

function visualStep(down) {
  const box = caretClientRect();
  if (!box) return null;
  const textBox = textEl(state.caret.row)?.getBoundingClientRect();
  const y = down ? box.top + ROW + 1 : box.top - 1;
  const right = textBox ? textBox.right - 2 : scroller.getBoundingClientRect().right - 4;
  const left = textBox ? textBox.left + 2 : box.left + 1;
  const x = Math.min(Math.max(box.left, left), right);
  const hit = document.elementFromPoint(x, y);
  const rowEl = hit && hit.closest ? hit.closest(".row") : null;
  if (!rowEl || rowEl.dataset.index == null) return null;
  const row = Number(rowEl.dataset.index);
  const el = rowEl.querySelector(".text");
  const ch = charOffsetAtPoint(el, x, y);
  if (ch != null) return { row, ch };
  const len = lineLength(row);
  const edge = el ? el.getBoundingClientRect().right : 0;
  return { row, ch: x >= edge ? len : 0 };
}

function visualEdge(toEnd) {
  const el = textEl(state.caret.row);
  const box = caretClientRect();
  const len = lineLength(state.caret.row);
  if (!el || !box) return toEnd ? len : 0;
  const same = (rect) => rect && Math.abs(rect.top - box.top) < ROW / 2;
  if (toEnd) {
    let lo = state.caret.ch;
    let hi = len;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (same(charRect(el, mid))) lo = mid;
      else hi = mid - 1;
    }
    return lo;
  }
  let lo = 0;
  let hi = state.caret.ch;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (same(charRect(el, mid))) hi = mid;
    else lo = mid + 1;
  }
  return lo;
}

function pointerCaret(event, extend) {
  const row = rowFromEvent(event);
  const ch = chFromEvent(event, row);
  moveCaret(row, ch, extend);
}

function onEditorKey(event) {
  if (event.isComposing || state.composing) return;
  const key = event.key;
  const extend = event.shiftKey;
  if (event.ctrlKey && !event.altKey && key.toLowerCase() === "a") {
    event.preventDefault();
    state.anchor = { row: 0, ch: 0 };
    state.caret = { row: Math.max(0, state.shown - 1), ch: 1000000000 };
    paint();
    return;
  }
  if (event.ctrlKey && !event.altKey && key.toLowerCase() === "c") {
    event.preventDefault();
    copySelection().catch((err) => showError(String(err)));
    return;
  }
  if (event.ctrlKey && !event.altKey && key.toLowerCase() === "v") {
    event.preventDefault();
    pasteText().catch((err) => showError(String(err)));
    return;
  }
  if (key === "Backspace" || key === "Delete") {
    event.preventDefault();
    if (hasSelection()) {
      const [start, end] = orderedRange();
      editRange(start, end, "").catch((err) => showError(String(err)));
      return;
    }
    if (key === "Backspace") {
      if (state.caret.ch === 0 && state.caret.row === 0) return;
      if (state.caret.ch === 0) {
        const prev = state.caret.row - 1;
        editRange({ row: prev, ch: lineLength(prev) }, state.caret, "").catch((err) => showError(String(err)));
      } else if (event.ctrlKey) {
        const [from] = wordAt(state.caret.row, state.caret.ch - 1);
        editRange({ row: state.caret.row, ch: from }, state.caret, "").catch((err) => showError(String(err)));
      } else {
        editRange({ row: state.caret.row, ch: state.caret.ch - 1 }, state.caret, "").catch((err) => showError(String(err)));
      }
    } else if (event.ctrlKey) {
      const [, to] = wordAt(state.caret.row, state.caret.ch);
      editRange(state.caret, { row: state.caret.row, ch: to }, "").catch((err) => showError(String(err)));
    } else {
      editRange(state.caret, { row: state.caret.row, ch: state.caret.ch + 1 }, "").catch((err) => showError(String(err)));
    }
    return;
  }
  if (key === "Enter") {
    event.preventDefault();
    const [start, end] = hasSelection() ? orderedRange() : [state.caret, state.caret];
    editRange(start, end, "\n").catch((err) => showError(String(err)));
    return;
  }
  if (key === "ArrowLeft" || key === "ArrowRight" || key === "ArrowUp" || key === "ArrowDown" || key === "Home" || key === "End") {
    event.preventDefault();
    let row = state.caret.row;
    let ch = state.caret.ch;
    if (key === "ArrowLeft") {
      if (event.ctrlKey) ch = wordAt(row, Math.max(0, ch - 1))[0];
      else if (ch === 0 && row > 0) {
        row -= 1;
        ch = lineLength(row);
      } else ch -= 1;
    } else if (key === "ArrowRight") {
      if (event.ctrlKey) ch = wordAt(row, ch)[1];
      else if (ch >= lineLength(row) && row + 1 < state.shown) {
        row += 1;
        ch = 0;
      } else ch += 1;
    } else if (key === "ArrowUp" || key === "ArrowDown") {
      const next = event.ctrlKey ? null : visualStep(key === "ArrowDown");
      if (next) {
        row = next.row;
        ch = next.ch;
      } else row += key === "ArrowDown" ? 1 : -1;
    } else if (key === "Home") {
      if (event.ctrlKey) {
        row = 0;
        ch = 0;
      } else ch = visualEdge(false);
    } else if (key === "End") {
      if (event.ctrlKey) {
        row = Math.max(0, state.shown - 1);
        ch = 1000000000;
      } else ch = visualEdge(true);
    }
    moveCaret(row, ch, extend);
  }
}

function scrub(input) {
  input.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    const origin = event.clientX;
    const base = contextCount(input);
    let moved = false;
    const move = (ev) => {
      if (!moved && Math.abs(ev.clientX - origin) < 6) return;
      moved = true;
      input.value = String(clamp(base + Math.round((ev.clientX - origin) / 8), 0, 10000));
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  });
}

$("open").addEventListener("click", () => pickFile().catch((err) => showError(String(err))));
pattern.addEventListener("keydown", (event) => {
  if (event.key === "Enter") {
    event.preventDefault();
    submitSearch().catch((err) => showError(String(err)));
  }
});
find.addEventListener("keydown", (event) => {
  if (event.key === "Enter") {
    event.preventDefault();
    jump(!event.shiftKey).catch((err) => showError(String(err)));
  }
});
exclude.addEventListener("input", scheduleExclude);
find.addEventListener("input", () => {
  state.findAt = null;
  state.findHit = null;
  scheduleFind();
});
caseBox.addEventListener("change", () => {
  state.caseTouched = true;
  state.findAt = null;
  state.findHit = null;
  scheduleExclude();
  scheduleFind();
});
regexBox.addEventListener("change", () => {
  if (regexBox.checked && !state.caseTouched) caseBox.checked = true;
});
numbersBox.addEventListener("change", () => {
  state.wrap.clear();
  paint();
});
window.addEventListener("resize", () => {
  state.wrap.clear();
  if (!activeId()) return;
  paint();
  refreshLines().catch((err) => showError(String(err)));
});
scrub(beforeBox);
scrub(afterBox);

scroller.addEventListener("scroll", () => {
  refreshLines().catch((err) => showError(String(err)));
  placeIme();
});
scroller.addEventListener("mousedown", (event) => {
  if (!activeId()) return;
  event.preventDefault();
  if (event.detail === 3) {
    const row = rowFromEvent(event);
    state.anchor = { row, ch: 0 };
    state.caret = { row, ch: lineLength(row) };
    paint();
  } else if (event.detail === 2) {
    const row = rowFromEvent(event);
    const ch = chFromEvent(event, row);
    const [from, to] = wordAt(row, ch);
    state.anchor = { row, ch: from };
    state.caret = { row, ch: to };
    paint();
  } else {
    state.drag = true;
    pointerCaret(event, event.shiftKey);
  }
  focusEditor();
});
window.addEventListener("mousemove", (event) => {
  if (!state.drag) return;
  pointerCaret(event, true);
});
window.addEventListener("mouseup", () => {
  state.drag = false;
});

ime.addEventListener("compositionstart", () => {
  state.composing = true;
  ime.classList.add("composing");
  placeCaret();
});
ime.addEventListener("compositionend", (event) => {
  state.composing = false;
  ime.classList.remove("composing");
  ime.value = "";
  insertText(event.data || "").catch((err) => showError(String(err)));
});
ime.addEventListener("input", () => {
  if (state.composing) return;
  const value = ime.value;
  ime.value = "";
  if (value) insertText(value).catch((err) => showError(String(err)));
});
ime.addEventListener("keydown", onEditorKey);
ime.addEventListener("focus", placeCaret);
ime.addEventListener("blur", placeCaret);

window.addEventListener("keydown", (event) => {
  if (event.ctrlKey && !event.altKey && event.key.toLowerCase() === "o") {
    event.preventDefault();
    pickFile().catch((err) => showError(String(err)));
    return;
  }
  if (event.ctrlKey && !event.altKey && event.key.toLowerCase() === "f") {
    event.preventDefault();
    openFind().catch((err) => showError(String(err)));
    return;
  }
  if (event.key === "F3") {
    event.preventDefault();
    jump(!event.shiftKey).catch((err) => showError(String(err)));
    return;
  }
  const typing = document.activeElement && document.activeElement.closest("header");
  if (!typing && event.ctrlKey && !event.altKey && event.key.toLowerCase() === "v" && !activeId()) {
    event.preventDefault();
    pasteText().catch((err) => showError(String(err)));
  }
});

tauri().event.listen("opened", (event) => {
  present(event.payload).catch((err) => showError(String(err)));
});
tauri().event.listen("open-failed", (event) => {
  showError(String(event.payload || "无法打开文件"));
});
tauri().event.listen("tauri://drag-drop", (event) => {
  const payload = event.payload || {};
  const paths = payload.paths || payload;
  const path = Array.isArray(paths) ? paths[0] : paths;
  if (typeof path === "string" && path) openPath(path).catch((err) => showError(String(err)));
});

invoke("snapshot")
  .then(async (view) => {
    applyView(view);
    if (view.active) {
      await refreshLines();
      recount();
      focusEditor();
    }
  })
  .catch((err) => showError(String(err)));
