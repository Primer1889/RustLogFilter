//! Tauri 窗口。过滤和搜索在 Rust 里完成，页面只拿当前看得见的行。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use logfilter::{filter_document, Document, FilterOptions, Matcher, Row, SearchKind};
use regex::Regex;
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

const PAGE: usize = 80;
const COPY_LIMIT: usize = 4 * 1024 * 1024;

struct Session {
    next_id: u64,
    file_doc: Option<Arc<Document>>,
    file_name: String,
    tabs: Vec<Tab>,
    active: usize,
}

struct Tab {
    id: u64,
    title: String,
    origin: bool,
    source: Source,
    base: RowList,
    rows: RowList,
    matcher: Option<Matcher>,
    matched: u64,
    error: String,
    elapsed_ms: Option<u64>,
}

enum Source {
    File,
    Owned(Arc<Document>),
}

enum RowList {
    All,
    List(Vec<Row>),
}

impl Default for Session {
    fn default() -> Self {
        Self {
            next_id: 0,
            file_doc: None,
            file_name: String::new(),
            tabs: Vec::new(),
            active: 0,
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TabDto {
    id: u64,
    title: String,
    origin: bool,
    active: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    tabs: Vec<TabDto>,
    active: Option<u64>,
    file_name: String,
    matched: u64,
    shown: u64,
    error: String,
    elapsed_ms: Option<u64>,
    mapping: bool,
    highlight: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LineDto {
    index: usize,
    number: u64,
    indent: bool,
    text: String,
    clipped: bool,
    filter: Vec<[usize; 2]>,
    find: Vec<[usize; 2]>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    shown: u64,
    /// 原文最大行号（1-based），用来定行号列宽
    max_number: u64,
    lines: Vec<LineDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Caret {
    view: View,
    line: usize,
    ch: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Hit {
    row: usize,
    ch: usize,
    end: usize,
    index: u64,
    total: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchInput {
    pattern: String,
    regex: bool,
    invert: bool,
    case_sensitive: bool,
    before: u32,
    after: u32,
    indent: bool,
    exclude: String,
    mapping: bool,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    tauri::Builder::default()
        .manage(Arc::new(Mutex::new(Session::default())))
        .invoke_handler(tauri::generate_handler![
            open_path,
            pick_file,
            blank_tab,
            close_tab,
            activate,
            snapshot,
            lines,
            overview,
            search,
            exclude,
            find_count,
            find_jump,
            edit,
            copy_selection,
            read_clipboard,
        ])
        .on_page_load(|webview, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                let window = webview.window();
                let _ = window.show();
                let _ = window.set_focus();
            }
        })
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_title(&format!("RustLogFilter {}", env!("CARGO_PKG_VERSION")));
            }
            Ok(())
        })
        .build(tauri::generate_context!())?
        .run(|app, event| {
            if let tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }),
                ..
            } = event
            {
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let state = Arc::clone(app.state::<Arc<Mutex<Session>>>().inner());
                let app = app.clone();
                let path = path.display().to_string();
                tauri::async_runtime::spawn(async move {
                    let opened = tauri::async_runtime::spawn_blocking(move || {
                        let mut session = state.lock().expect("session");
                        load_file(&mut session, path)?;
                        Ok::<_, String>(session.view())
                    })
                    .await;
                    let Some(window) = app.get_webview_window(&label) else {
                        return;
                    };
                    match opened {
                        Ok(Ok(view)) => {
                            let _ = window.emit("opened", view);
                        }
                        Ok(Err(err)) => {
                            let _ = window.emit("open-failed", err);
                        }
                        Err(err) => {
                            let _ = window.emit("open-failed", err.to_string());
                        }
                    }
                });
            }
        });
    Ok(())
}

fn load_file(session: &mut Session, path: String) -> Result<(), String> {
    let bytes = std::fs::read(&path).map_err(|err| format!("无法读取文件：{err}"))?;
    let name = PathBuf::from(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or(path);
    session.open_document(Document::from_bytes(bytes), name);
    Ok(())
}

async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn snapshot(state: tauri::State<'_, Arc<Mutex<Session>>>) -> View {
    state.lock().expect("session").view()
}

#[tauri::command]
async fn open_path(
    state: tauri::State<'_, Arc<Mutex<Session>>>,
    path: String,
) -> Result<View, String> {
    let state = Arc::clone(&state);
    off_thread(move || {
        let mut session = state.lock().expect("session");
        load_file(&mut session, path)?;
        Ok(session.view())
    })
    .await?
}

#[tauri::command]
fn pick_file(state: tauri::State<'_, Arc<Mutex<Session>>>) -> Result<View, String> {
    let path = rfd::FileDialog::new()
        .set_title("打开日志")
        .add_filter("日志和文本", &["log", "txt"])
        .add_filter("所有文件", &["*"])
        .pick_file();
    let Some(path) = path else {
        return Ok(state.lock().expect("session").view());
    };
    let mut session = state.lock().expect("session");
    load_file(&mut session, path.display().to_string())?;
    Ok(session.view())
}

#[tauri::command]
fn blank_tab(state: tauri::State<'_, Arc<Mutex<Session>>>) -> View {
    let mut session = state.lock().expect("session");
    session.add_blank();
    session.view()
}

#[tauri::command]
fn close_tab(state: tauri::State<'_, Arc<Mutex<Session>>>, id: u64) -> View {
    let mut session = state.lock().expect("session");
    session.close(id);
    session.view()
}

#[tauri::command]
fn activate(state: tauri::State<'_, Arc<Mutex<Session>>>, id: u64) -> View {
    let mut session = state.lock().expect("session");
    if let Some(index) = session.tabs.iter().position(|tab| tab.id == id) {
        session.active = index;
    }
    session.view()
}

#[tauri::command]
async fn lines(
    state: tauri::State<'_, Arc<Mutex<Session>>>,
    id: u64,
    start: usize,
    limit: usize,
    find: String,
    case_sensitive: bool,
) -> Result<Page, String> {
    let state = Arc::clone(&state);
    off_thread(move || {
        let session = state.lock().expect("session");
    let tab = session.tab(id).ok_or("标签不存在")?;
    let doc = session.doc_of(tab).ok_or("没有打开的文本")?;
    let shown = tab.row_count(&doc);
    let start = start.min(shown);
    let end = shown.min(start.saturating_add(limit.min(PAGE)));
    let finder = find_matcher(&find, case_sensitive);
    let mut lines = Vec::with_capacity(end - start);
    for index in start..end {
        let Some((line, indent)) = tab.row_at(index) else {
            continue;
        };
        let raw = if (line as usize) < doc.line_count() {
            doc.line(line as usize).into_owned()
        } else {
            String::new()
        };
        let (text, clipped) = clip_line(&raw);
        let filter = tab
            .matcher
            .as_ref()
            .map(|matcher| char_ranges(&text, &matcher.hit_ranges(&text)))
            .unwrap_or_default();
        let find_hits = finder
            .as_ref()
            .map(|matcher| char_ranges(&text, &matcher.hit_ranges(&text)))
            .unwrap_or_default();
        lines.push(LineDto {
            index,
            number: u64::from(line) + 1,
            indent,
            text,
            clipped,
            filter,
            find: find_hits,
        });
    }
        Ok(Page {
            shown: shown as u64,
            max_number: doc.line_count() as u64,
            lines,
        })
    })
    .await?
}

#[tauri::command]
async fn overview(
    state: tauri::State<'_, Arc<Mutex<Session>>>,
    id: u64,
    slots: u32,
) -> Result<String, String> {
    let state = Arc::clone(&state);
    off_thread(move || {
        let session = state.lock().expect("session");
        let tab = session.tab(id).ok_or("标签不存在")?;
        let doc = session.doc_of(tab).ok_or("没有打开的文本")?;
        let shown = tab.row_count(&doc);
        let slots = slots as usize;
        if shown == 0 || slots == 0 {
            return Ok(String::new());
        }
        let mut out = vec![b' '; slots];
        for row in 0..shown {
            let Some((line, _)) = tab.row_at(row) else {
                continue;
            };
            if (line as usize) >= doc.line_count() {
                continue;
            }
            let mark = match logcat_level(doc.line(line as usize).as_ref()) {
                Some('W') => b'w',
                Some('E') | Some('F') => b'e',
                _ => continue,
            };
            let slot = (row * slots / shown).min(slots - 1);
            if mark == b'e' {
                out[slot] = b'e';
            } else if out[slot] == b' ' {
                out[slot] = b'w';
            }
        }
        Ok(String::from_utf8(out).expect("overview marks are ascii"))
    })
    .await?
}

#[tauri::command]
async fn search(state: tauri::State<'_, Arc<Mutex<Session>>>, input: SearchInput) -> Result<View, String> {
    let state = Arc::clone(&state);
    off_thread(move || {
    let mut session = state.lock().expect("session");
    if input.pattern.is_empty() {
        return Ok(session.view());
    }
    let source = session
        .tabs
        .get(session.active)
        .map(|tab| match &tab.source {
            Source::File => Source::File,
            Source::Owned(doc) => Source::Owned(doc.clone()),
        })
        .ok_or("没有打开的文本")?;
    let doc = match &source {
        Source::File => session.file_doc.clone().ok_or("没有打开的文件")?,
        Source::Owned(doc) => doc.clone(),
    };
    let kind = if input.regex {
        SearchKind::Regex
    } else {
        SearchKind::Literal
    };
    if input.mapping && is_r8_mapping(&doc) {
        return Ok(search_mapping(&mut session, &doc, source, &input, kind));
    }
    let started = Instant::now();
    let built = Matcher::new(&input.pattern, kind, input.case_sensitive, input.invert);
    let (mut rows, matcher, matched, mut error) = match built {
        Ok(matcher) => {
            let filtered = filter_document(
                &doc,
                &matcher,
                &FilterOptions {
                    before_context: input.before.min(10_000) as usize,
                    after_context: input.after.min(10_000) as usize,
                    indent_context: input.indent,
                    indent_width: 4,
                    ..FilterOptions::default()
                },
            );
            (
                RowList::List(filtered.rows),
                Some(matcher),
                filtered.matched,
                String::new(),
            )
        }
        Err(err) => (RowList::List(Vec::new()), None, 0, err.to_string()),
    };
    let title = if input.invert {
        format!("排除 {}", input.pattern)
    } else {
        input.pattern.clone()
    };
    if error.is_empty() {
        if let Some(pattern) = exclusion_regex(&input.exclude) {
            match Matcher::new(&pattern, SearchKind::Regex, input.case_sensitive, true) {
                Ok(excluder) => rows = RowList::List(without_matches(&doc, &rows, &excluder)),
                Err(err) => error = err.to_string(),
            }
        }
    }
    let id = session.alloc_id();
    session.tabs.push(Tab {
        id,
        title,
        origin: false,
        source,
        base: rows.clone_list(),
        rows,
        matcher,
        matched,
        error,
        elapsed_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
    });
    session.active = session.tabs.len() - 1;
    Ok(session.view())
    })
    .await?
}

#[tauri::command]
async fn exclude(
    state: tauri::State<'_, Arc<Mutex<Session>>>,
    id: u64,
    text: String,
    case_sensitive: bool,
) -> Result<View, String> {
    let state = Arc::clone(&state);
    off_thread(move || {
    let mut session = state.lock().expect("session");
    let Some(index) = session.tabs.iter().position(|tab| tab.id == id) else {
        return Ok(session.view());
    };
    let doc = session
        .doc_of(&session.tabs[index])
        .ok_or("没有打开的文本")?;
    let tab = &mut session.tabs[index];
    match exclusion_regex(&text) {
        None => {
            tab.rows = tab.base.clone_list();
            tab.error.clear();
        }
        Some(pattern) => match Matcher::new(&pattern, SearchKind::Regex, case_sensitive, true) {
            Ok(matcher) => {
                tab.rows = RowList::List(without_matches(&doc, &tab.base, &matcher));
                tab.error.clear();
            }
            Err(err) => tab.error = err.to_string(),
        },
    }
    Ok(session.view())
    })
    .await?
}

#[tauri::command]
async fn find_count(
    state: tauri::State<'_, Arc<Mutex<Session>>>,
    id: u64,
    find: String,
    case_sensitive: bool,
) -> Result<u64, String> {
    let state = Arc::clone(&state);
    off_thread(move || {
    let session = state.lock().expect("session");
    let tab = session.tab(id).ok_or("标签不存在")?;
    let doc = session.doc_of(tab).ok_or("没有打开的文本")?;
    let Some(matcher) = find_matcher(&find, case_sensitive) else {
        return Ok(0);
    };
    let mut total = 0u64;
    for index in 0..tab.row_count(&doc) {
        if let Some((line, _)) = tab.row_at(index) {
            if (line as usize) < doc.line_count() {
                total = total.saturating_add(matcher.hit_count(doc.line(line as usize).as_ref()) as u64);
            }
        }
    }
    Ok(total)
    })
    .await?
}

#[tauri::command]
async fn find_jump(
    state: tauri::State<'_, Arc<Mutex<Session>>>,
    id: u64,
    find: String,
    case_sensitive: bool,
    from_row: usize,
    from_ch: usize,
    forward: bool,
    inclusive: bool,
) -> Result<Option<Hit>, String> {
    let state = Arc::clone(&state);
    off_thread(move || {
    let session = state.lock().expect("session");
    let tab = session.tab(id).ok_or("标签不存在")?;
    let doc = session.doc_of(tab).ok_or("没有打开的文本")?;
    let Some(matcher) = find_matcher(&find, case_sensitive) else {
        return Ok(None);
    };
    let count = tab.row_count(&doc);
    let mut hits = Vec::new();
    for cursor in 0..count {
        let Some((line, _)) = tab.row_at(cursor) else {
            continue;
        };
        if (line as usize) >= doc.line_count() {
            continue;
        }
        let text = doc.line(line as usize);
        for range in char_ranges(text.as_ref(), &matcher.hit_ranges(text.as_ref())) {
            hits.push((cursor, range[0], range[1]));
        }
    }
    let Some(found) = pick_occurrence(&hits, from_row, from_ch, forward, inclusive) else {
        return Ok(None);
    };
    Ok(Some(Hit {
        row: found.row,
        ch: found.start,
        end: found.end,
        index: found.index,
        total: found.total,
    }))
    })
    .await?
}

#[tauri::command]
async fn edit(
    state: tauri::State<'_, Arc<Mutex<Session>>>,
    id: u64,
    start_line: usize,
    start_ch: usize,
    end_line: usize,
    end_ch: usize,
    insert: String,
) -> Result<Caret, String> {
    let state = Arc::clone(&state);
    off_thread(move || {
    let mut session = state.lock().expect("session");
    let index = session
        .tabs
        .iter()
        .position(|tab| tab.id == id)
        .ok_or("标签不存在")?;
    session.materialize(index);
    let (doc_line, doc_ch, end_doc_line, end_doc_ch) = {
        let tab = &session.tabs[index];
        let doc = session.doc_of(tab).ok_or("没有打开的文本")?;
        let (a_line, a_ch) = displayed_to_doc(tab, &doc, start_line, start_ch)?;
        let (b_line, b_ch) = displayed_to_doc(tab, &doc, end_line, end_ch)?;
        (a_line, a_ch, b_line, b_ch)
    };
    let (start_line, start_ch, end_line, end_ch) =
        order_edit(doc_line, doc_ch, end_doc_line, end_doc_ch);
    let inserted = insert.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let file_edit = matches!(session.tabs[index].source, Source::File);
    let (caret_line, caret_ch) = if file_edit {
        let mut doc = session.file_doc.clone().ok_or("没有打开的文件")?;
        session.file_doc = None;
        let caret = Arc::make_mut(&mut doc).edit(start_line, start_ch, end_line, end_ch, &insert);
        session.file_doc = Some(doc);
        for tab in &mut session.tabs {
            if matches!(tab.source, Source::File) {
                tab.remap(start_line as u32, start_ch, end_line as u32, end_ch, inserted);
            }
        }
        caret
    } else {
        let tab = &mut session.tabs[index];
        let Source::Owned(doc) = &mut tab.source else {
            return Err("没有可编辑的文本".to_owned());
        };
        Arc::make_mut(doc).edit(start_line, start_ch, end_line, end_ch, &insert)
    };
    let view = session.view();
    Ok(Caret {
        view,
        line: caret_line,
        ch: caret_ch,
    })
    })
    .await?
}

#[tauri::command]
async fn copy_selection(
    state: tauri::State<'_, Arc<Mutex<Session>>>,
    id: u64,
    start_line: usize,
    start_ch: usize,
    end_line: usize,
    end_ch: usize,
) -> Result<(), String> {
    let state = Arc::clone(&state);
    off_thread(move || {
    let session = state.lock().expect("session");
    let tab = session.tab(id).ok_or("标签不存在")?;
    let doc = session.doc_of(tab).ok_or("没有打开的文本")?;
    let (mut a_line, a_ch, mut b_line, b_ch) =
        order_edit(start_line, start_ch, end_line, end_ch);
    let last = tab.row_count(&doc).saturating_sub(1);
    a_line = a_line.min(last);
    b_line = b_line.min(last);
    let mut out = String::new();
    for row in a_line..=b_line {
        if row > a_line {
            out.push('\n');
        }
        let Some((line, _)) = tab.row_at(row) else {
            continue;
        };
        let text = if (line as usize) < doc.line_count() {
            doc.line(line as usize).into_owned()
        } else {
            String::new()
        };
        let chars: Vec<char> = text.chars().collect();
        let from = if row == a_line { a_ch.min(chars.len()) } else { 0 };
        let to = if row == b_line {
            b_ch.min(chars.len())
        } else {
            chars.len()
        };
        for ch in chars.iter().take(to).skip(from) {
            out.push(*ch);
            if out.len() > COPY_LIMIT {
                return Err("选区太大，只复制了前面的 4 MB".to_owned());
            }
        }
    }
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set_text(out))
        .map_err(|err| err.to_string())
    })
    .await?
}

#[tauri::command]
fn read_clipboard() -> Result<String, String> {
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.get_text())
        .map_err(|err| err.to_string())
}

impl Session {
    fn alloc_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn view(&self) -> View {
        let active = self.tabs.get(self.active);
        let (matched, shown, error, elapsed_ms) = if let Some(tab) = active {
            let shown = self
                .doc_of(tab)
                .map(|doc| tab.row_count(&doc) as u64)
                .unwrap_or(0);
            (tab.matched, shown, tab.error.clone(), tab.elapsed_ms)
        } else {
            (0, 0, String::new(), None)
        };
        View {
            tabs: self
                .tabs
                .iter()
                .enumerate()
                .map(|(index, tab)| TabDto {
                    id: tab.id,
                    title: tab.title.clone(),
                    origin: tab.origin,
                    active: index == self.active,
                })
                .collect(),
            active: active.map(|tab| tab.id),
            file_name: self.file_name.clone(),
            matched,
            shown,
            error,
            elapsed_ms,
            mapping: active
                .and_then(|tab| self.doc_of(tab))
                .is_some_and(|doc| is_r8_mapping(&doc)),
            highlight: None,
        }
    }

    fn tab(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    fn doc_of(&self, tab: &Tab) -> Option<Arc<Document>> {
        match &tab.source {
            Source::File => self.file_doc.clone(),
            Source::Owned(doc) => Some(doc.clone()),
        }
    }

    fn open_document(&mut self, doc: Document, name: String) {
        self.file_doc = Some(Arc::new(doc));
        let title = if name.is_empty() {
            "原文".to_owned()
        } else {
            name.clone()
        };
        self.file_name = name;
        let matched = self.file_doc.as_ref().map(|doc| doc.line_count() as u64).unwrap_or(0);
        self.tabs.clear();
        let id = self.alloc_id();
        self.tabs.push(Tab {
            id,
            title,
            origin: true,
            source: Source::File,
            base: RowList::All,
            rows: RowList::All,
            matcher: None,
            matched,
            error: String::new(),
            elapsed_ms: Some(0),
        });
        self.active = 0;
    }

    fn add_blank(&mut self) {
        let used = self
            .tabs
            .iter()
            .filter(|tab| tab.title == "空白" || tab.title.starts_with("空白 "))
            .count();
        let title = if used == 0 {
            "空白".to_owned()
        } else {
            format!("空白 {}", used + 1)
        };
        let id = self.alloc_id();
        self.tabs.push(Tab {
            id,
            title,
            origin: false,
            source: Source::Owned(Arc::new(Document::blank())),
            base: RowList::All,
            rows: RowList::All,
            matcher: None,
            matched: 0,
            error: String::new(),
            elapsed_ms: None,
        });
        self.active = self.tabs.len() - 1;
    }

    fn close(&mut self, id: u64) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let active_id = self.tabs.get(self.active).map(|tab| tab.id);
        let closing_active = active_id == Some(id);
        if self.tabs[index].origin {
            self.file_doc = None;
            self.file_name.clear();
            self.tabs.retain(|tab| !matches!(tab.source, Source::File));
        } else {
            self.tabs.remove(index);
        }
        if self.tabs.is_empty() {
            self.active = 0;
            return;
        }
        if !closing_active {
            if let Some(active_id) = active_id {
                if let Some(index) = self.tabs.iter().position(|tab| tab.id == active_id) {
                    self.active = index;
                    return;
                }
            }
        }
        self.active = index.min(self.tabs.len() - 1);
    }

    fn materialize(&mut self, index: usize) {
        let listed = self
            .tabs
            .get(index)
            .is_some_and(|tab| matches!(tab.rows, RowList::List(_)));
        if !listed {
            return;
        }
        let Some(doc) = self.doc_of(&self.tabs[index]) else {
            return;
        };
        let mut text = String::new();
        let count = self.tabs[index].row_count(&doc);
        for row in 0..count {
            if row > 0 {
                text.push('\n');
            }
            if let Some((line, _)) = self.tabs[index].row_at(row) {
                if (line as usize) < doc.line_count() {
                    text.push_str(doc.line(line as usize).as_ref());
                }
            }
        }
        let owned = Arc::new(if text.is_empty() {
            Document::blank()
        } else {
            Document::from_bytes(text.into_bytes())
        });
        let tab = &mut self.tabs[index];
        tab.source = Source::Owned(owned);
        tab.base = RowList::All;
        tab.rows = RowList::All;
    }
}

impl Tab {
    fn row_count(&self, doc: &Document) -> usize {
        match &self.rows {
            RowList::All => doc.line_count(),
            RowList::List(rows) => rows.len(),
        }
    }

    fn row_at(&self, index: usize) -> Option<(u32, bool)> {
        match &self.rows {
            RowList::All => Some((index as u32, false)),
            RowList::List(rows) => rows.get(index).map(|row| (row.index, row.indent)),
        }
    }

    fn remap(&mut self, start_line: u32, start_ch: usize, end_line: u32, end_ch: usize, inserted: u32) {
        let RowList::List(rows) = &mut self.rows else {
            return;
        };
        rows.retain_mut(|row| match remap_line(row.index, start_line, start_ch, end_line, end_ch, inserted) {
            Some(index) => {
                row.index = index;
                true
            }
            None => false,
        });
        if let RowList::List(base) = &mut self.base {
            base.retain_mut(|row| {
                match remap_line(row.index, start_line, start_ch, end_line, end_ch, inserted) {
                    Some(index) => {
                        row.index = index;
                        true
                    }
                    None => false,
                }
            });
        }
    }
}

impl RowList {
    fn clone_list(&self) -> Self {
        match self {
            Self::All => Self::All,
            Self::List(rows) => Self::List(rows.clone()),
        }
    }
}

fn displayed_to_doc(tab: &Tab, doc: &Document, row: usize, ch: usize) -> Result<(usize, usize), String> {
    match &tab.rows {
        RowList::All => Ok((row.min(doc.line_count().saturating_sub(1)), ch)),
        RowList::List(_) => Ok((row, ch)),
    }
}

fn order_edit(
    a_line: usize,
    a_ch: usize,
    b_line: usize,
    b_ch: usize,
) -> (usize, usize, usize, usize) {
    if (b_line, b_ch) < (a_line, a_ch) {
        (b_line, b_ch, a_line, a_ch)
    } else {
        (a_line, a_ch, b_line, b_ch)
    }
}

fn remap_line(
    index: u32,
    start_line: u32,
    start_ch: usize,
    end_line: u32,
    end_ch: usize,
    inserted_newlines: u32,
) -> Option<u32> {
    if end_line == start_line {
        return Some(if index <= start_line {
            index
        } else {
            index + inserted_newlines
        });
    }
    let start_deleted = start_ch == 0;
    let end_merged = !start_deleted || end_ch > 0;
    let removed = |line: u32| -> bool {
        if line == start_line {
            return start_deleted;
        }
        if line == end_line {
            return end_merged;
        }
        (start_line + 1..end_line).contains(&line)
    };
    if removed(index) {
        return None;
    }
    let removed_before = (start_line..index).filter(|line| removed(*line)).count() as u32;
    let added = if index > start_line {
        inserted_newlines
    } else {
        0
    };
    Some(index - removed_before + added)
}

fn search_mapping(
    session: &mut Session,
    doc: &Document,
    source: Source,
    input: &SearchInput,
    kind: SearchKind,
) -> View {
    let started = Instant::now();
    let matcher = match Matcher::new(&input.pattern, kind, input.case_sensitive, false) {
        Ok(matcher) => matcher,
        Err(err) => {
            if let Some(tab) = session.tabs.get_mut(session.active) {
                tab.error = err.to_string();
            }
            return session.view();
        }
    };
    let Some((rows, matched)) = mapping_class_rows(doc, &matcher) else {
        let mut view = session.view();
        view.highlight = Some(input.pattern.clone());
        return view;
    };
    let list = RowList::List(rows);
    let id = session.alloc_id();
    session.tabs.push(Tab {
        id,
        title: input.pattern.clone(),
        origin: false,
        source,
        base: list.clone_list(),
        rows: list,
        matcher: Some(matcher),
        matched,
        error: String::new(),
        elapsed_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
    });
    session.active = session.tabs.len() - 1;
    session.view()
}

/// R8 mapping 文件头。只看开头几十行，避免把普通日志误认成映射。
fn is_r8_mapping(doc: &Document) -> bool {
    let last = doc.line_count().min(40);
    let mut compiler = false;
    let mut id = false;
    for index in 0..last {
        let line = doc.line(index);
        if line.contains("# compiler: R8") {
            compiler = true;
        }
        if line.contains("com.android.tools.r8.mapping") {
            id = true;
        }
    }
    compiler || id
}

/// 类映射行没有缩进。`->` 左边是混淆前的原始类名。
fn class_original(line: &str) -> Option<&str> {
    let line = line.trim_end();
    if line.is_empty() || line.starts_with(|ch: char| ch.is_whitespace()) || line.starts_with('#') {
        return None;
    }
    let (left, right) = line.split_once(" -> ")?;
    if left.is_empty() || !right.ends_with(':') {
        return None;
    }
    Some(left)
}

/// 原始类名命中时，带上后面的字段、方法和注释，直到下一个类。
fn mapping_class_rows(doc: &Document, matcher: &Matcher) -> Option<(Vec<Row>, u64)> {
    let mut rows = Vec::new();
    let mut matched = 0u64;
    let mut capturing = false;
    for index in 0..doc.line_count() {
        let line = doc.line(index);
        if let Some(original) = class_original(line.as_ref()) {
            capturing = matcher.keeps(original);
            if capturing {
                matched += 1;
                rows.push(Row {
                    index: index as u32,
                    indent: false,
                });
            }
            continue;
        }
        if capturing {
            rows.push(Row {
                index: index as u32,
                indent: false,
            });
        }
    }
    if matched == 0 {
        None
    } else {
        Some((rows, matched))
    }
}

fn exclusion_regex(text: &str) -> Option<String> {
    let mut parts = text.split('|').map(str::trim).filter(|part| !part.is_empty());
    let first = parts.next()?;
    let mut pattern = regex::escape(first);
    for part in parts {
        pattern.push('|');
        pattern.push_str(&regex::escape(part));
    }
    Some(pattern)
}

fn without_matches(doc: &Document, rows: &RowList, matcher: &Matcher) -> Vec<Row> {
    let keep = |index: u32| {
        let index = index as usize;
        index < doc.line_count() && matcher.keeps(doc.line(index).as_ref())
    };
    match rows {
        RowList::All => (0..doc.line_count())
            .filter(|index| keep(*index as u32))
            .map(|index| Row {
                index: index as u32,
                indent: false,
            })
            .collect(),
        RowList::List(rows) => rows.iter().copied().filter(|row| keep(row.index)).collect(),
    }
}

struct Found {
    row: usize,
    start: usize,
    end: usize,
    index: u64,
    total: u64,
}

/// 在已按阅读顺序排好的命中里取下一处或上一处。到头后从另一头继续。
fn pick_occurrence(
    hits: &[(usize, usize, usize)],
    from_row: usize,
    from_ch: usize,
    forward: bool,
    inclusive: bool,
) -> Option<Found> {
    let total = hits.len() as u64;
    if total == 0 {
        return None;
    }
    let mut picked = None;
    for (offset, &(row, start, end)) in hits.iter().enumerate() {
        let index = offset as u64 + 1;
        let after = row > from_row || (row == from_row && if inclusive { end > from_ch } else { start > from_ch });
        let before = row < from_row || (row == from_row && if inclusive { start <= from_ch } else { start < from_ch });
        let take = if forward { after } else { before };
        if !take {
            continue;
        }
        picked = Some(Found {
            row,
            start,
            end,
            index,
            total,
        });
        if forward {
            break;
        }
    }
    picked.or_else(|| {
        let (offset, &(row, start, end)) = if forward {
            hits.first().map(|hit| (0usize, hit))?
        } else {
            hits.last().map(|hit| (hits.len() - 1, hit))?
        };
        Some(Found {
            row,
            start,
            end,
            index: offset as u64 + 1,
            total,
        })
    })
}

fn logcat_level(text: &str) -> Option<char> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"^\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3}\s+\d+\s+\d+\s+([VDIWEF])\s")
            .expect("logcat level pattern")
    });
    re.captures(text)
        .and_then(|caps| caps.get(1))
        .and_then(|m| m.as_str().chars().next())
}

fn find_matcher(find: &str, case_sensitive: bool) -> Option<Matcher> {
    if find.is_empty() {
        None
    } else {
        Matcher::new(find, SearchKind::Literal, case_sensitive, false).ok()
    }
}

fn char_ranges(text: &str, ranges: &[(usize, usize)]) -> Vec<[usize; 2]> {
    ranges
        .iter()
        .filter_map(|&(start, end)| {
            if !text.is_char_boundary(start) || !text.is_char_boundary(end.min(text.len())) {
                return None;
            }
            let end = end.min(text.len());
            Some([text[..start].chars().count(), text[..end].chars().count()])
        })
        .collect()
}

fn clip_line(text: &str) -> (String, bool) {
    const LIMIT: usize = 20_000;
    if text.chars().count() <= LIMIT {
        return (text.to_owned(), false);
    }
    let end = text
        .char_indices()
        .nth(LIMIT)
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    (text[..end].to_owned(), true)
}

#[cfg(test)]
mod tests {
    use super::{class_original, is_r8_mapping, mapping_class_rows, pick_occurrence, remap_line};
    use logfilter::{Document, Matcher, SearchKind};

    #[test]
    fn find_walks_each_match_and_wraps() {
        let hits = [(0, 1, 3), (0, 5, 7), (2, 0, 2)];
        let next = pick_occurrence(&hits, 0, 1, true, false).unwrap();
        assert_eq!((next.row, next.start, next.index, next.total), (0, 5, 2, 3));
        let wrapped = pick_occurrence(&hits, 2, 0, true, false).unwrap();
        assert_eq!((wrapped.row, wrapped.start, wrapped.index), (0, 1, 1));
        let previous = pick_occurrence(&hits, 0, 1, false, false).unwrap();
        assert_eq!((previous.row, previous.start, previous.index), (2, 0, 3));
        let here = pick_occurrence(&hits, 0, 2, true, true).unwrap();
        assert_eq!((here.row, here.start, here.index), (0, 1, 1));
    }

    #[test]
    fn editing_the_source_moves_filtered_line_numbers() {
        assert_eq!(remap_line(0, 0, 2, 0, 2, 1), Some(0));
        assert_eq!(remap_line(1, 0, 2, 0, 2, 1), Some(2));
        assert_eq!(remap_line(1, 0, 2, 1, 0, 0), None);
        assert_eq!(remap_line(2, 1, 0, 2, 0, 0), Some(1));
        assert_eq!(remap_line(1, 1, 0, 2, 0, 0), None);
    }

    #[test]
    fn mapping_search_keeps_the_whole_class_when_the_original_name_matches() {
        let text = "\
# compiler: R8
# {\"id\":\"com.android.tools.r8.mapping\",\"version\":\"2.2\"}
android.support.customtabs.ICustomTabsCallback$Stub$Proxy -> android.support.customtabs.ccacd$ccacd$ccacd:
# {\"id\":\"sourceFile\",\"fileName\":\"ICustomTabsCallback.java\"}
    android.os.IBinder mRemote -> cbbcca
    0:2:void extraCallback(java.lang.String,android.os.Bundle):239:239 -> extraCallback
other.Class -> a.b:
    int count -> a
";
        let doc = Document::from_bytes(text.as_bytes().to_vec());
        assert!(is_r8_mapping(&doc));
        assert_eq!(
            class_original("android.support.customtabs.ICustomTabsCallback$Stub$Proxy -> android.support.customtabs.ccacd$ccacd$ccacd:"),
            Some("android.support.customtabs.ICustomTabsCallback$Stub$Proxy")
        );
        assert!(class_original("    android.os.IBinder mRemote -> cbbcca").is_none());
        let matcher = Matcher::new("ICustomTabsCallback", SearchKind::Literal, true, false).unwrap();
        let (rows, matched) = mapping_class_rows(&doc, &matcher).unwrap();
        assert_eq!(matched, 1);
        let lines: Vec<_> = rows.iter().map(|row| doc.line(row.index as usize).into_owned()).collect();
        assert_eq!(lines[0], "android.support.customtabs.ICustomTabsCallback$Stub$Proxy -> android.support.customtabs.ccacd$ccacd$ccacd:");
        assert!(lines.iter().any(|line| line.contains("mRemote")));
        assert!(lines.iter().any(|line| line.contains("extraCallback")));
        assert!(lines.iter().all(|line| !line.starts_with("other.Class")));
        let missed = Matcher::new("cbbcca", SearchKind::Literal, true, false).unwrap();
        assert!(mapping_class_rows(&doc, &missed).is_none());
    }
}
