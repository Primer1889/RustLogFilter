const ROW = 22;
const PAGE = 80;

const $ = (id) => document.getElementById(id);
const pattern = $("pattern");
const exclude = $("exclude");
const excludeCount = $("exclude-count");
const find = $("find");
const findCount = $("find-count");
const regexBox = $("regex");
const invertBox = $("invert");
const caseBox = $("case");
const numbersBox = $("numbers");
const indentBox = $("indent");
const tabsEl = $("tabs");
const errorEl = $("error");
const emptyEl = $("empty");
const scroller = $("scroller");
const canvas = $("canvas");
const overviewEl = $("overview");
const overviewMarks = $("overview-marks");
const overviewLens = $("overview-lens");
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
  numDigits: 5,
  composing: false,
  wrap: new Map(),
  goalX: null,
  gliding: false,
  glideSpan: null,
  overviewDrag: null,
};

let fetchGen = 0;
let findGen = 0;
let overviewGen = 0;
let excludeTimer = 0;

function tauri() {
  return window.__TAURI__;
}

async function invoke(name, args) {
  return tauri().core.invoke(name, args || {});
}

function showError(text) {
  const message = String(text || "");
  if (!message || message.includes("标签不存在")) {
    errorEl.hidden = true;
    errorEl.textContent = "";
    return;
  }
  errorEl.hidden = false;
  errorEl.textContent = message;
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
  if (!exclude.value || !activeId()) excludeCount.textContent = "";
  else excludeCount.textContent = "剩余 " + state.view.shown + " 行";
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
  $("mapping-mode").hidden = !view.mapping;
}

function resetViewPort() {
  state.caret = { row: 0, ch: 0 };
  state.anchor = null;
  state.lines.clear();
  state.wrap.clear();
  state.maxWidth = 0;
  state.findAt = null;
  state.findHit = null;
  state.goalX = null;
  scroller.scrollTop = 0;
  scroller.scrollLeft = 0;
}

function lineHeight(index) {
  const height = state.wrap.get(index);
  if (!height || height <= ROW + 1) return ROW;
  return height + ROW * 2;
}

function rowTop(index) {
  let extra = 0;
  for (const [row, height] of state.wrap) {
    if (row < index && height > ROW + 1) extra += height - ROW + ROW * 2;
  }
  return index * ROW + extra;
}

function contentHeight() {
  let extra = 0;
  for (const height of state.wrap.values()) {
    if (height > ROW + 1) extra += height - ROW + ROW * 2;
  }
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
  setNumDigits(page.maxNumber);
  state.lines.clear();
  for (const line of page.lines) state.lines.set(line.index, line);
  paint();
}

function setNumDigits(maxNumber) {
  const digits = Math.max(1, String(Math.max(0, Number(maxNumber) || 0)).length);
  if (digits === state.numDigits) return;
  state.numDigits = digits;
  document.documentElement.style.setProperty("--num-ch", String(digits));
}

function paint() {
  canvas.replaceChildren();
  canvas.style.width = "100%";
  const viewRows = Math.max(1, Math.ceil(scroller.clientHeight / ROW));
  const first = state.glideSpan ? state.glideSpan[0] : rowIndexAt(scroller.scrollTop);
  const last = state.glideSpan ? state.glideSpan[1] : first + viewRows + 4;
  const pad = state.glideSpan ? 0 : 2;
  for (const line of state.lines.values()) {
    if (line.index < first - pad || line.index > last) continue;
    const row = document.createElement("div");
    row.className = "row" + (line.indent ? " indent" : "");
    row.dataset.index = String(line.index);
    row.style.top = rowTop(line.index) + "px";
    if (numbersBox.checked) {
      const num = document.createElement("span");
      num.className = "num";
      num.textContent = String(line.number).padStart(state.numDigits, " ");
      row.append(num);
    }
    const text = document.createElement("span");
    text.className = "text";
    const level = logcatLevel(line.text);
    if (level) text.classList.add("level-" + level.toLowerCase());
    text.append(...segments(line));
    row.append(text);
    canvas.append(row);
  }
  let changed = false;
  for (const row of canvas.querySelectorAll(".row")) {
    const index = Number(row.dataset.index);
    const height = Math.max(ROW, row.offsetHeight);
    const previous = state.wrap.get(index) || ROW;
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
  paintOverviewLens();
}

// logcat: 12-01 14:47:09.680  4975  5015 W Tag: message
function logcatLevel(text) {
  const match = /^(\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3})\s+\d+\s+\d+\s+([VDIWEF])\s/.exec(text);
  return match ? match[2] : null;
}

function overviewMetrics() {
  const track = overviewEl.clientHeight || scroller.clientHeight || 0;
  const view = scroller.clientHeight || 0;
  const total = Math.max(contentHeight(), 1);
  const maxScroll = Math.max(0, total - view);
  const lensH = Math.min(track, Math.max(24, Math.round((view / total) * track)));
  const lensTop = maxScroll <= 0 ? 0 : Math.round((scroller.scrollTop / maxScroll) * (track - lensH));
  return { track, view, total, maxScroll, lensH, lensTop };
}

function paintOverviewLens() {
  if (overviewEl.hidden) return;
  const { track, maxScroll, lensH, lensTop } = overviewMetrics();
  if (track <= 0) return;
  overviewLens.style.height = lensH + "px";
  overviewLens.style.top = lensTop + "px";
  overviewLens.hidden = maxScroll <= 0 && contentHeight() <= scroller.clientHeight;
}

function scrollOverviewTo(clientY, center) {
  const rect = overviewEl.getBoundingClientRect();
  const { track, view, total, maxScroll } = overviewMetrics();
  if (track <= 0 || maxScroll <= 0) return;
  const y = clamp(clientY - rect.top, 0, track);
  const top = center
    ? (y / track) * total - view / 2
    : (y / track) * maxScroll;
  scroller.scrollTop = clamp(top, 0, maxScroll);
}

async function refreshOverview() {
  const gen = ++overviewGen;
  const id = activeId();
  const height = scroller.clientHeight | 0;
  if (!id || height <= 0) {
    overviewEl.hidden = true;
    return;
  }
  const marks = await invoke("overview", { id, slots: height });
  if (gen !== overviewGen) return;
  if (!marks) {
    overviewEl.hidden = true;
    return;
  }
  overviewEl.hidden = false;
  const styles = getComputedStyle(document.documentElement);
  const width = Math.max(16, parseFloat(styles.getPropertyValue("--overview-w")) || 56);
  const dpr = window.devicePixelRatio || 1;
  overviewMarks.width = Math.max(1, Math.round(width * dpr));
  overviewMarks.height = Math.max(1, Math.round(height * dpr));
  overviewEl.style.width = width + "px";
  overviewEl.style.height = height + "px";
  const ctx = overviewMarks.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, width, height);
  const warn = styles.getPropertyValue("--warn").trim() || "#dcdcaa";
  const err = styles.getPropertyValue("--error").trim() || "#f48771";
  for (let y = 0; y < marks.length; y++) {
    const ch = marks.charAt(y);
    if (ch === " ") continue;
    ctx.fillStyle = ch === "e" ? err : warn;
    ctx.fillRect(3, y, width - 6, 1);
  }
  paintOverviewLens();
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

function locateChars(el, from, to) {
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  let seen = 0;
  let startNode = null;
  let startOff = 0;
  let endNode = null;
  let endOff = 0;
  let node = walker.nextNode();
  while (node) {
    const content = node.textContent || "";
    if (content === " …") break;
    const parts = Array.from(content);
    const nodeEnd = seen + parts.length;
    const utf16 = (count) => parts.slice(0, count).join("").length;
    if (startNode == null && from < nodeEnd) {
      startNode = node;
      startOff = utf16(Math.max(0, from - seen));
    }
    if (endNode == null && to <= nodeEnd) {
      endNode = node;
      endOff = utf16(Math.max(0, to - seen));
    }
    seen = nodeEnd;
    if (startNode && endNode) break;
    node = walker.nextNode();
  }
  if (!startNode || !endNode) return null;
  return { startNode, startOff, endNode, endOff };
}

function spanRect(el, from, to) {
  if (!el || to <= from) return null;
  const loc = locateChars(el, from, to);
  if (!loc) return null;
  const range = document.createRange();
  range.setStart(loc.startNode, loc.startOff);
  range.setEnd(loc.endNode, loc.endOff);
  const rects = range.getClientRects();
  return rects.length ? rects[rects.length - 1] : null;
}

function charRect(el, ch) {
  if (!el) return null;
  if (ch > 0) {
    const prev = spanRect(el, ch - 1, ch);
    if (prev) return prev;
  }
  const first = spanRect(el, ch, ch + 1);
  return first || el.getBoundingClientRect();
}

function caretClientRect() {
  const el = textEl(state.caret.row);
  const rowEl = el ? el.closest(".row") : canvas.querySelector(`.row[data-index="${state.caret.row}"]`);
  const textBox = el ? el.getBoundingClientRect() : null;
  const rowBox = rowEl ? rowEl.getBoundingClientRect() : null;
  const originLeft = textBox ? textBox.left : rowBox ? rowBox.left : 0;
  const originTop = rowBox ? rowBox.top : 0;
  const ch = state.caret.ch;
  let left = originLeft;
  let top = originTop;
  let height = ROW;
  if (el && ch > 0) {
    const prev = spanRect(el, ch - 1, ch);
    if (prev && prev.height >= 1) {
      left = Math.max(originLeft, prev.right - 1);
      top = prev.top;
      height = prev.height;
    }
  } else if (el) {
    const first = spanRect(el, 0, 1);
    if (first && first.height >= 1) {
      left = Math.max(originLeft, first.left);
      top = first.top;
      height = first.height;
    }
  }
  return { left, top, bottom: top + height, height, width: 0, right: left };
}

function placeCaret() {
  const visible = Boolean(activeId()) && state.shown > 0 && !hasSelection() && !state.composing && document.activeElement === ime;
  caretEl.hidden = !visible;
  if (!visible) return;
  const rect = caretClientRect();
  const host = canvas.getBoundingClientRect();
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
  refreshOverview().catch((err) => showError(String(err)));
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
  refreshOverview().catch((err) => showError(String(err)));
  focusEditor();
}

async function blankTab() {
  const view = await invoke("blank_tab");
  resetViewPort();
  applyView(view);
  await refreshLines();
  refreshOverview().catch((err) => showError(String(err)));
  focusEditor();
}

async function closeTab(id) {
  const view = await invoke("close_tab", { id });
  resetViewPort();
  applyView(view);
  await refreshLines();
  recount();
  refreshOverview().catch((err) => showError(String(err)));
}

async function activate(id) {
  if (id === activeId()) return;
  const view = await invoke("activate", { id });
  resetViewPort();
  applyView(view);
  await refreshLines();
  recount();
  refreshOverview().catch((err) => showError(String(err)));
  focusEditor();
}

async function submitSearch() {
  if (!activeId() || !pattern.value) return;
  rememberHistory("pattern", pattern.value);
  const view = await invoke("search", {
    input: {
      pattern: pattern.value,
      regex: regexBox.checked,
      invert: invertBox.checked,
      caseSensitive: caseBox.checked,
      before: 0,
      after: 0,
      indent: indentBox.checked,
      exclude: exclude.value,
      mapping: !$("mapping-mode").hidden,
    },
  });
  if (view.highlight) {
    find.value = view.highlight;
    applyView(view);
    state.findAt = null;
    state.findHit = null;
    await refreshLines();
    refreshOverview().catch((err) => showError(String(err)));
    await jump(true);
    return;
  }
  resetViewPort();
  applyView(view);
  await refreshLines();
  recount();
  refreshOverview().catch((err) => showError(String(err)));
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
  refreshOverview().catch((err) => showError(String(err)));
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

let jumpToken = 0;

async function jump(forward) {
  const token = ++jumpToken;
  const id = activeId();
  if (!id || !find.value) {
    state.findAt = null;
    state.findHit = null;
    state.findTotal = 0;
    renderStatus();
    return;
  }
  rememberHistory("find", find.value);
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
  if (token !== jumpToken) return;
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
  renderStatus();
  const stayInFind = document.activeElement === find;
  await glideTo(scrollTopFor(hit.row));
  if (token !== jumpToken) return;
  await refreshLines();
  if (token !== jumpToken) return;
  const corrected = scrollTopFor(hit.row);
  if (Math.abs(corrected - scroller.scrollTop) > 12) await glideTo(corrected);
  if (token !== jumpToken) return;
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
  refreshOverview().catch((err) => showError(String(err)));
  reveal(state.caret.row);
  focusEditor();
  const point = caretClientRect();
  if (point) state.goalX = point.left;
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

function moveCaret(row, ch, extend, keepColumn) {
  row = clamp(row, 0, Math.max(0, state.shown - 1));
  ch = Math.max(0, ch);
  if (extend && !state.anchor) state.anchor = { ...state.caret };
  if (!extend) state.anchor = null;
  if (state.lines.has(row)) ch = Math.min(ch, lineLength(row));
  state.caret = { row, ch };
  reveal(row);
  paint();
  if (keepColumn && state.goalX != null) {
    const el = textEl(state.caret.row);
    const point = caretClientRect();
    if (el && point) {
      const next = chNear(el, state.goalX, point.top + point.height / 2, lineLength(state.caret.row));
      if (next !== state.caret.ch) {
        state.caret.ch = next;
        paint();
      }
    }
  } else {
    const point = caretClientRect();
    if (point) state.goalX = point.left;
  }
}

function reveal(row) {
  const top = rowTop(row);
  const bottom = top + lineHeight(row);
  if (top < scroller.scrollTop) scroller.scrollTop = top;
  const viewBottom = scroller.scrollTop + scroller.clientHeight;
  if (bottom > viewBottom) scroller.scrollTop = bottom - scroller.clientHeight;
}

function scrollTopFor(row) {
  const top = rowTop(row);
  const height = lineHeight(row);
  const view = scroller.clientHeight || 0;
  const margin = Math.min(96, Math.max(ROW * 2, view * 0.22));
  const max = Math.max(0, contentHeight() - view);
  let next = scroller.scrollTop;
  if (top < next + margin) next = top - margin;
  else if (top + height > next + view - margin) next = top + height + margin - view;
  if (Math.abs(next - scroller.scrollTop) > view * 1.2) next = top - (view - height) / 2;
  return clamp(next, 0, max);
}

let glideToken = 0;

function clearGlideStyle() {
  canvas.style.transition = "";
  canvas.style.transform = "";
  canvas.style.opacity = "";
}

function wait(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function loadSpan(start, limit) {
  const id = activeId();
  const gen = ++fetchGen;
  if (!id) return false;
  const page = await invoke("lines", {
    id,
    start,
    limit,
    find: find.value,
    caseSensitive: caseBox.checked,
  });
  if (gen !== fetchGen) return false;
  state.shown = Number(page.shown);
  setNumDigits(page.maxNumber);
  for (const line of page.lines) state.lines.set(line.index, line);
  return true;
}

function animateScroll(from, to, token) {
  const distance = Math.abs(to - from);
  const duration = Math.min(340, Math.max(140, distance * 0.45));
  const start = performance.now();
  return new Promise((resolve) => {
    const step = (now) => {
      if (token !== glideToken) {
        resolve();
        return;
      }
      const t = Math.min(1, (now - start) / duration);
      const eased = 1 - Math.pow(1 - t, 3);
      scroller.scrollTop = from + (to - from) * eased;
      if (t < 1) requestAnimationFrame(step);
      else resolve();
    };
    requestAnimationFrame(step);
  });
}

async function glideFar(top, token) {
  const dir = top > scroller.scrollTop ? 1 : -1;
  const shift = Math.round(Math.min(88, (scroller.clientHeight || 400) * 0.14));
  canvas.style.transition = "transform 150ms cubic-bezier(.2,.7,.2,1), opacity 150ms ease";
  canvas.style.transform = `translateY(${-dir * shift}px)`;
  canvas.style.opacity = "0.2";
  await wait(150);
  if (token !== glideToken) return;
  canvas.style.transition = "none";
  scroller.scrollTop = top;
  canvas.style.transform = `translateY(${dir * shift}px)`;
  await refreshLines();
  if (token !== glideToken) return;
  void canvas.offsetWidth;
  canvas.style.transition = "transform 200ms cubic-bezier(.2,.7,.2,1), opacity 200ms ease";
  canvas.style.transform = "translateY(0)";
  canvas.style.opacity = "1";
  await wait(200);
}

async function glideTo(top) {
  const from = scroller.scrollTop;
  if (Math.abs(top - from) < 2) return;
  const token = ++glideToken;
  clearGlideStyle();
  state.gliding = true;
  try {
    const view = scroller.clientHeight || ROW;
    const startRow = Math.max(0, rowIndexAt(Math.min(from, top)) - 4);
    const endRow = rowIndexAt(Math.max(from, top)) + Math.ceil(view / ROW) + 8;
    if (endRow - startRow <= PAGE) {
      state.glideSpan = [startRow, endRow];
      await loadSpan(startRow, endRow - startRow);
      if (token !== glideToken) return;
      paint();
      await animateScroll(from, top, token);
    } else {
      await glideFar(top, token);
    }
  } finally {
    if (token === glideToken) {
      state.gliding = false;
      state.glideSpan = null;
      clearGlideStyle();
    }
  }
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

function chNear(el, x, y, len) {
  if (!el || len <= 0) return 0;
  const box = el.getBoundingClientRect();
  if (x < box.left) return 0;
  let guess = charOffsetAtPoint(el, x, y);
  if (guess == null) guess = len;
  guess = clamp(guess, 0, len);
  let best = guess;
  let bestD = Infinity;
  for (let ch = Math.max(0, guess - 3); ch <= Math.min(len, guess + 3); ch++) {
    const prev = ch > 0 ? spanRect(el, ch - 1, ch) : null;
    const first = ch === 0 ? spanRect(el, 0, 1) : null;
    const left = prev ? prev.right : first ? first.left : box.left;
    const top = prev ? prev.top : first ? first.top : box.top;
    const height = prev ? prev.height : first ? first.height : ROW;
    const dx = left - x;
    const dy = top + height / 2 - y;
    const dist = dx * dx + dy * dy;
    if (dist < bestD) {
      bestD = dist;
      best = ch;
    }
  }
  return best;
}

function chFromEvent(event, row) {
  const line = state.lines.get(row);
  if (!line) return 0;
  const el = textEl(row);
  if (!el) return 0;
  return chNear(el, event.clientX, event.clientY, charsOf(line.text).length);
}

function rowAtPoint(x, y) {
  const stack = document.elementsFromPoint ? document.elementsFromPoint(x, y) : [document.elementFromPoint(x, y)];
  for (const node of stack) {
    if (!node || node.id === "ime" || node.id === "caret") continue;
    const rowEl = node.closest ? node.closest(".row") : null;
    if (rowEl) return rowEl;
  }
  return null;
}

function visualStep(down) {
  const box = caretClientRect();
  if (!box) return null;
  if (state.goalX == null) state.goalX = box.left;
  const x = state.goalX;
  const y = down ? box.top + ROW + 2 : box.top - ROW + 2;
  const rowEl = rowAtPoint(x, y);
  if (!rowEl || rowEl.dataset.index == null) return null;
  const row = Number(rowEl.dataset.index);
  const el = rowEl.querySelector(".text");
  const ch = chNear(el, x, y, lineLength(row));
  if (row === state.caret.row && ch === state.caret.ch) return null;
  return { row, ch };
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
    let keepColumn = false;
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
      const down = key === "ArrowDown";
      keepColumn = true;
      const next = event.ctrlKey ? null : visualStep(down);
      if (next) {
        row = next.row;
        ch = next.ch;
      } else if ((down && row + 1 < state.shown) || (!down && row > 0)) {
        row += down ? 1 : -1;
        const el = textEl(row);
        if (el && state.goalX != null) ch = chNear(el, state.goalX, el.getBoundingClientRect().top + ROW / 2, lineLength(row));
      }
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
    moveCaret(row, ch, extend, keepColumn);
  }
}

const HISTORY_LIMIT = { pattern: 20, exclude: 50, find: 20 };
const HISTORY_KEY = "logfilter.history.v1";

function readHistory() {
  try {
    const data = JSON.parse(localStorage.getItem(HISTORY_KEY) || "{}");
    const list = (kind) => {
      const items = Array.isArray(data[kind]) ? data[kind] : [];
      return items.filter((item) => typeof item === "string" && item.trim()).slice(0, HISTORY_LIMIT[kind]);
    };
    return { pattern: list("pattern"), exclude: list("exclude"), find: list("find") };
  } catch {
    return { pattern: [], exclude: [], find: [] };
  }
}

function rememberHistory(kind, text) {
  const value = String(text || "").trim();
  if (!value) return false;
  const store = readHistory();
  store[kind] = [value, ...store[kind].filter((item) => item !== value)].slice(0, HISTORY_LIMIT[kind]);
  localStorage.setItem(HISTORY_KEY, JSON.stringify(store));
  return true;
}

function attachHistory(input, kind, apply) {
  const host = input.parentElement;
  const menu = document.createElement("div");
  menu.className = "history-menu";
  menu.hidden = true;
  host.append(menu);
  const render = () => {
    menu.replaceChildren();
    for (const item of readHistory()[kind]) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "history-item";
      button.textContent = item;
      button.title = item;
      button.addEventListener("mousedown", (event) => {
        event.preventDefault();
        input.value = item;
        menu.hidden = true;
        apply();
      });
      menu.append(button);
    }
  };
  input.addEventListener("focus", () => {
    render();
    menu.hidden = menu.childElementCount === 0;
  });
  input.addEventListener("blur", () => {
    menu.hidden = true;
  });
  input.addEventListener("keydown", (event) => {
    if (event.key === "Escape" || (kind === "find" && event.key === "Enter")) menu.hidden = true;
  });
}

attachHistory(pattern, "pattern", () => {
  submitSearch().catch((err) => showError(String(err)));
});
attachHistory(exclude, "exclude", () => {
  if (exclude.value) excludeCount.textContent = "…";
  else excludeCount.textContent = "";
  scheduleExclude();
});
attachHistory(find, "find", () => {
  state.findAt = null;
  state.findHit = null;
  jump(true).catch((err) => showError(String(err)));
});
$("save-exclude").addEventListener("click", () => {
  rememberHistory("exclude", exclude.value);
});
$("clear-exclude").addEventListener("click", () => {
  if (!exclude.value) return;
  exclude.value = "";
  excludeCount.textContent = "";
  clearTimeout(excludeTimer);
  applyExclude().catch((err) => showError(String(err)));
});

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
$("find-prev").addEventListener("click", () => {
  jump(false).catch((err) => showError(String(err)));
});
$("find-next").addEventListener("click", () => {
  jump(true).catch((err) => showError(String(err)));
});
exclude.addEventListener("input", () => {
  if (exclude.value) excludeCount.textContent = "…";
  else excludeCount.textContent = "";
  scheduleExclude();
});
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
  refreshOverview().catch((err) => showError(String(err)));
});

scroller.addEventListener("scroll", () => {
  if (!state.gliding) refreshLines().catch((err) => showError(String(err)));
  paintOverviewLens();
  placeIme();
});

overviewEl.addEventListener("mousedown", (event) => {
  if (!activeId() || overviewEl.hidden) return;
  event.preventDefault();
  event.stopPropagation();
  if (event.target === overviewLens) {
    state.overviewDrag = {
      startY: event.clientY,
      startScroll: scroller.scrollTop,
    };
    return;
  }
  scrollOverviewTo(event.clientY, true);
});

overviewEl.addEventListener("wheel", (event) => {
  if (!activeId() || overviewEl.hidden) return;
  event.preventDefault();
  scroller.scrollTop += event.deltaY;
}, { passive: false });

scroller.addEventListener("mousedown", (event) => {
  if (!activeId()) return;
  if (event.target.closest("#overview")) return;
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
  if (state.overviewDrag) {
    const { track, maxScroll, lensH } = overviewMetrics();
    if (track > lensH && maxScroll > 0) {
      const delta = event.clientY - state.overviewDrag.startY;
      const moved = (delta / (track - lensH)) * maxScroll;
      scroller.scrollTop = clamp(state.overviewDrag.startScroll + moved, 0, maxScroll);
    }
    return;
  }
  if (!state.drag) return;
  pointerCaret(event, true);
});
window.addEventListener("mouseup", () => {
  state.drag = false;
  state.overviewDrag = null;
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
invoke("snapshot")
  .then(async (view) => {
    applyView(view);
    if (view.active) {
      await refreshLines();
      recount();
      refreshOverview().catch((err) => showError(String(err)));
      focusEditor();
    }
  })
  .catch((err) => showError(String(err)));
