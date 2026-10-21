use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use logfilter::{filter_document, Document, FilterOptions, Matcher, Row, SearchKind};

const FONT_SIZE: f32 = 14.0;
const INDENT: f32 = 16.0;
const NUMBER_GAP: f32 = 10.0;
const ROW_GAP: f32 = 2.0;

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_title("RustLogFilter"),
        ..Default::default()
    };
    eframe::run_native(
        "RustLogFilter",
        options,
        Box::new(|cc| Ok(Box::new(LogApp::new(cc)))),
    )
}

struct LogApp {
    pattern: String,
    exclude: String,
    find: String,
    find_matcher: Option<Matcher>,
    /// 当前高亮命中在结果列表中的行。`None` 表示下一次从窗口里的当前行开始。
    find_row: Option<usize>,
    find_jump: Option<usize>,
    /// 结果文本里的选区。锚点和活动端可以跨多行。
    selection: Option<Selection>,
    find_query: u64,
    find_total: Option<u64>,
    /// `before[i]` 是第 i 行之前已经出现的高亮次数。
    find_before: Vec<u32>,
    find_count_dirty: bool,
    find_count_at: Instant,
    find_count_rx: Option<Receiver<FindCountDone>>,
    visible_row: usize,
    regex: bool,
    invert: bool,
    case_sensitive: bool,
    case_touched: bool,
    line_numbers: bool,
    indent_context: bool,
    before: u32,
    after: u32,
    /// 一行被窗口折成多行时，在最后一行后面再空出的行数。
    wrap_blanks: u32,
    doc: Option<Arc<Document>>,
    doc_id: u64,
    file_name: String,
    /// 查找过滤之后、去掉之前的结果。
    base_rows: Rows,
    rows: Rows,
    matched: u64,
    matcher: Option<Matcher>,
    error: String,
    elapsed: Option<Duration>,
    filtering: bool,
    loading: bool,
    exclude_dirty: bool,
    exclude_at: Instant,
    exclude_id: u64,
    exclude_rx: Option<Receiver<ExcludeDone>>,
    excluding: bool,
    load_rx: Option<Receiver<LoadDone>>,
    load_id: u64,
    filter_id: u64,
    tabs: Vec<ResultTab>,
    active: usize,
    tab_seq: u64,
    search_jobs: Vec<SearchJob>,
    rows_stamp: u64,
    wrap: Option<WrapLayout>,
}

struct WrapLayout {
    doc_id: u64,
    stamp: u64,
    width_px: i32,
    line_numbers: bool,
    pixels: u32,
    blanks: u32,
    prefix: Vec<f32>,
    row_height: f32,
    plain_width: f32,
    indent_width: f32,
    number_width: f32,
    digits: usize,
}

#[derive(Clone)]
enum Rows {
    None,
    All,
    Filtered(Arc<Vec<Row>>),
}

struct LoadDone {
    id: u64,
    name: String,
    result: Result<Document, String>,
}

struct FilterDone {
    id: u64,
    doc_id: u64,
    elapsed: Duration,
    result: Result<FilterOutput, String>,
}

struct FilterOutput {
    rows: Vec<Row>,
    matched: u64,
    matcher: Matcher,
}

struct FindCountDone {
    id: u64,
    stamp: u64,
    total: u32,
    before: Vec<u32>,
}

struct ExcludeDone {
    id: u64,
    tab_id: u64,
    rows: Vec<Row>,
}

#[derive(Clone)]
struct ResultTab {
    id: u64,
    title: String,
    base_rows: Rows,
    rows: Rows,
    matcher: Option<Matcher>,
    matched: u64,
    elapsed: Option<Duration>,
    error: String,
}

struct SearchJob {
    id: u64,
    title: String,
    rx: Receiver<FilterDone>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TextPos {
    row: usize,
    /// 行文本里的字符下标，不是字节下标。
    cursor: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Selection {
    anchor: TextPos,
    head: TextPos,
}

impl LogApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        load_fonts(&cc.egui_ctx);
        Self {
            pattern: String::new(),
            exclude: String::new(),
            find: String::new(),
            find_matcher: None,
            find_row: None,
            find_jump: None,
            selection: None,
            find_query: 0,
            find_total: None,
            find_before: Vec::new(),
            find_count_dirty: false,
            find_count_at: Instant::now(),
            find_count_rx: None,
            visible_row: 0,
            regex: false,
            invert: false,
            case_sensitive: false,
            case_touched: false,
            line_numbers: true,
            indent_context: false,
            before: 0,
            after: 0,
            wrap_blanks: 1,
            doc: None,
            doc_id: 0,
            file_name: String::new(),
            base_rows: Rows::None,
            rows: Rows::None,
            matched: 0,
            matcher: None,
            error: String::new(),
            elapsed: None,
            filtering: false,
            loading: false,
            exclude_dirty: false,
            exclude_at: Instant::now(),
            exclude_id: 0,
            exclude_rx: None,
            excluding: false,
            load_rx: None,
            load_id: 0,
            filter_id: 0,
            tabs: Vec::new(),
            active: 0,
            tab_seq: 0,
            search_jobs: Vec::new(),
            rows_stamp: 0,
            wrap: None,
        }
    }

    fn set_rows(&mut self, rows: Rows) {
        self.rows = rows;
        self.rows_stamp = self.rows_stamp.wrapping_add(1);
        self.find_row = None;
        self.find_jump = None;
        self.selection = None;
        self.mark_find_count();
        self.sync_active_tab();
    }

    fn sync_active_tab(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        tab.base_rows = self.base_rows.clone();
        tab.rows = self.rows.clone();
        tab.matcher = self.matcher.clone();
        tab.matched = self.matched;
        tab.elapsed = self.elapsed;
        tab.error = self.error.clone();
    }

    fn set_base(&mut self, rows: Rows) {
        self.base_rows = rows;
        self.start_exclude();
    }

    fn mark_exclude(&mut self) {
        self.exclude_dirty = true;
        self.exclude_at = Instant::now();
    }

    /// 从当前过滤结果里去掉命中排除项的行。没有排除项时原样显示。
    fn start_exclude(&mut self) {
        self.exclude_dirty = false;
        self.exclude_id = self.exclude_id.wrapping_add(1);
        let id = self.exclude_id;
        let tab_id = self.tabs.get(self.active).map(|tab| tab.id).unwrap_or(0);
        let Some(pattern) = exclusion_regex(&self.exclude) else {
            self.excluding = false;
            self.set_rows(self.base_rows.clone());
            return;
        };
        let Some(doc) = self.doc.clone() else {
            self.excluding = false;
            self.set_rows(Rows::None);
            return;
        };
        let matcher = match Matcher::new(&pattern, SearchKind::Regex, self.case_sensitive, true) {
            Ok(matcher) => matcher,
            Err(_) => {
                self.excluding = false;
                self.set_rows(self.base_rows.clone());
                return;
            }
        };
        let base = self.base_rows.clone();
        self.excluding = true;
        let (tx, rx) = mpsc::channel();
        self.exclude_rx = Some(rx);
        thread::spawn(move || {
            let rows = without_matches(&doc, &base, &matcher);
            let _ = tx.send(ExcludeDone { id, tab_id, rows });
        });
    }

    fn sync_find(&mut self) {
        self.find_row = None;
        self.find_jump = None;
        if self.find.is_empty() {
            self.find_matcher = None;
            self.find_count_dirty = false;
            self.find_total = None;
            self.find_before.clear();
            return;
        }
        self.find_matcher =
            Matcher::new(&self.find, SearchKind::Literal, self.case_sensitive, false).ok();
        self.mark_find_count();
    }

    fn mark_find_count(&mut self) {
        self.find_total = None;
        self.find_before.clear();
        self.find_count_dirty = self.find_matcher.is_some() && self.doc.is_some();
        self.find_count_at = Instant::now();
    }

    fn request_find_count(&mut self) {
        self.find_count_dirty = false;
        let Some(doc) = self.doc.clone() else {
            return;
        };
        let Some(matcher) = self.find_matcher.clone() else {
            return;
        };
        self.find_query += 1;
        let id = self.find_query;
        let stamp = self.rows_stamp;
        let rows = self.rows.clone();
        let count = self.row_count();
        let (tx, rx) = mpsc::channel();
        self.find_count_rx = Some(rx);
        thread::spawn(move || {
            let mut before = Vec::with_capacity(count);
            let mut total = 0u32;
            for index in 0..count {
                before.push(total);
                if let Some((line, _)) = row_of(&rows, index) {
                    let hits = matcher.hit_count(doc.line(line as usize).as_ref()) as u32;
                    total = total.saturating_add(hits);
                }
            }
            let _ = tx.send(FindCountDone {
                id,
                stamp,
                total,
                before,
            });
        });
    }

    /// 在当前结果里循环跳到下一处或上一处高亮，并记下来要滚到哪一行。
    fn cycle_find(&mut self, forward: bool) {
        let Some(matcher) = self.find_matcher.clone() else {
            return;
        };
        let Some(doc) = self.doc.clone() else {
            return;
        };
        let count = self.row_count();
        let start = match (forward, self.find_row) {
            (true, Some(row)) => row.wrapping_add(1),
            (false, Some(row)) => row.wrapping_add(count.saturating_sub(1)),
            (_, None) => self.visible_row,
        };
        let hit = step_hit(count, start, forward, |index| {
            self.row_at(index).is_some_and(|(line, _)| {
                matcher.keeps(doc.line(line as usize).as_ref())
            })
        });
        self.find_row = hit;
        self.find_jump = hit;
    }

    fn open_dialog(&mut self) {
        let path = rfd::FileDialog::new()
            .set_title("打开日志")
            .add_filter("日志和文本", &["log", "txt"])
            .add_filter("所有文件", &["*"])
            .pick_file();
        if let Some(path) = path {
            self.start_load(path);
        }
    }

    fn start_load(&mut self, path: PathBuf) {
        self.load_id += 1;
        self.filter_id += 1;
        let id = self.load_id;
        self.loading = true;
        self.filtering = false;
        self.error.clear();
        self.file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let (tx, rx) = mpsc::channel();
        self.load_rx = Some(rx);
        thread::spawn(move || {
            let result = std::fs::read(&path)
                .map(Document::from_bytes)
                .map_err(|err| err.to_string());
            let _ = tx.send(LoadDone {
                id,
                name: path.display().to_string(),
                result,
            });
        });
    }

    /// 打开或换文件后，只留下原文标签。过滤结果不写进这一页。
    fn reset_source_tab(&mut self) {
        self.search_jobs.clear();
        self.filtering = false;
        self.excluding = false;
        self.exclude_id = self.exclude_id.wrapping_add(1);
        self.tab_seq += 1;
        let matched = self.doc.as_ref().map(|doc| doc.line_count() as u64).unwrap_or(0);
        self.tabs = vec![ResultTab {
            id: self.tab_seq,
            title: "原文".to_owned(),
            base_rows: Rows::All,
            rows: Rows::All,
            matcher: None,
            matched,
            elapsed: Some(Duration::ZERO),
            error: String::new(),
        }];
        self.active = 0;
        self.base_rows = Rows::All;
        self.matched = matched;
        self.matcher = None;
        self.elapsed = Some(Duration::ZERO);
        self.error.clear();
        self.set_rows(Rows::All);
        self.start_exclude();
    }

    fn submit_search(&mut self) {
        let Some(doc) = self.doc.clone() else {
            return;
        };
        if self.pattern.is_empty() {
            return;
        }
        self.filter_id += 1;
        let id = self.filter_id;
        let doc_id = self.doc_id;
        let title = search_tab_title(&self.pattern, self.invert);
        let pattern = self.pattern.clone();
        let regex = self.regex;
        let invert = self.invert;
        let case_sensitive = self.case_sensitive;
        let before = self.before as usize;
        let after = self.after as usize;
        let indent_context = self.indent_context;
        let (tx, rx) = mpsc::channel();
        self.search_jobs.push(SearchJob { id, title, rx });
        self.filtering = true;
        thread::spawn(move || {
            let started = Instant::now();
            let kind = if regex {
                SearchKind::Regex
            } else {
                SearchKind::Literal
            };
            let result = match Matcher::new(&pattern, kind, case_sensitive, invert) {
                Ok(matcher) => {
                    let opts = FilterOptions {
                        before_context: before,
                        after_context: after,
                        indent_context,
                        indent_width: 4,
                        ..FilterOptions::default()
                    };
                    let filtered = filter_document(&doc, &matcher, &opts);
                    Ok(FilterOutput {
                        rows: filtered.rows,
                        matched: filtered.matched,
                        matcher,
                    })
                }
                Err(err) => Err(err.to_string()),
            };
            let _ = tx.send(FilterDone {
                id,
                doc_id,
                elapsed: started.elapsed(),
                result,
            });
        });
    }

    fn open_filtered_tab(&mut self, title: String, done: FilterDone) {
        let (base, matcher, matched, error) = match done.result {
            Ok(output) => (
                Rows::Filtered(Arc::new(output.rows)),
                Some(output.matcher),
                output.matched,
                String::new(),
            ),
            Err(err) => (Rows::Filtered(Arc::new(Vec::new())), None, 0, err),
        };
        self.tab_seq += 1;
        self.tabs.push(ResultTab {
            id: self.tab_seq,
            title,
            base_rows: base.clone(),
            rows: base.clone(),
            matcher: matcher.clone(),
            matched,
            elapsed: Some(done.elapsed),
            error: error.clone(),
        });
        self.active = self.tabs.len() - 1;
        self.base_rows = base.clone();
        self.matcher = matcher;
        self.matched = matched;
        self.elapsed = Some(done.elapsed);
        self.error = error;
        self.set_rows(base);
        if exclusion_regex(&self.exclude).is_some() {
            self.start_exclude();
        }
    }

    fn activate(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs[index].clone();
        self.active = index;
        self.base_rows = tab.base_rows;
        self.matcher = tab.matcher;
        self.matched = tab.matched;
        self.elapsed = tab.elapsed;
        self.error = tab.error;
        self.set_rows(tab.rows);
    }

    /// 关掉原文等于放下当前文件，过滤标签一并清掉，之后可以再打开另一份。
    fn close_document(&mut self) {
        self.load_id += 1;
        self.filter_id += 1;
        self.doc_id = self.load_id;
        self.search_jobs.clear();
        self.filtering = false;
        self.loading = false;
        self.excluding = false;
        self.exclude_id = self.exclude_id.wrapping_add(1);
        self.doc = None;
        self.file_name.clear();
        self.tabs.clear();
        self.active = 0;
        self.base_rows = Rows::None;
        self.matcher = None;
        self.matched = 0;
        self.elapsed = None;
        self.error.clear();
        self.wrap = None;
        self.set_rows(Rows::None);
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if index == 0 {
            self.close_document();
            return;
        }
        self.tabs.remove(index);
        if self.active == index {
            self.activate(index.min(self.tabs.len() - 1));
        } else if self.active > index {
            self.active -= 1;
        }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.load_rx {
            if let Ok(done) = rx.try_recv() {
                self.loading = false;
                if done.id == self.load_id {
                    match done.result {
                        Ok(doc) => {
                            self.doc_id = done.id;
                            self.file_name = Path::new(&done.name)
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or(done.name);
                            self.doc = Some(Arc::new(doc));
                            self.reset_source_tab();
                        }
                        Err(err) => {
                            self.error = format!("无法读取文件：{err}");
                            self.doc = None;
                            self.tabs.clear();
                            self.active = 0;
                            self.search_jobs.clear();
                            self.filtering = false;
                            self.set_base(Rows::None);
                        }
                    }
                }
            }
        }

        let jobs = std::mem::take(&mut self.search_jobs);
        let mut pending = Vec::new();
        for job in jobs {
            match job.rx.try_recv() {
                Ok(done) if done.id == job.id && done.doc_id == self.doc_id => {
                    self.open_filtered_tab(job.title, done);
                }
                Ok(_) | Err(mpsc::TryRecvError::Disconnected) => {}
                Err(mpsc::TryRecvError::Empty) => pending.push(job),
            }
        }
        self.search_jobs.extend(pending);
        self.filtering = !self.search_jobs.is_empty();

        if let Some(rx) = &self.find_count_rx {
            if let Ok(done) = rx.try_recv() {
                if done.id == self.find_query && done.stamp == self.rows_stamp {
                    self.find_total = Some(done.total as u64);
                    self.find_before = done.before;
                }
            }
        }

        if let Some(rx) = &self.exclude_rx {
            if let Ok(done) = rx.try_recv() {
                if done.id == self.exclude_id {
                    self.excluding = false;
                    let rows = Rows::Filtered(Arc::new(done.rows));
                    if let Some(index) = self.tabs.iter().position(|tab| tab.id == done.tab_id) {
                        if index == self.active {
                            self.set_rows(rows);
                        } else {
                            self.tabs[index].rows = rows;
                        }
                    }
                }
            }
        }

        if self.find_count_dirty && self.find_count_at.elapsed() >= Duration::from_millis(120) {
            self.request_find_count();
        }
        if self.exclude_dirty && self.exclude_at.elapsed() >= Duration::from_millis(120) {
            self.start_exclude();
        }
        let counting = self.find_matcher.is_some() && self.find_total.is_none();
        if self.loading
            || self.filtering
            || self.excluding
            || self.exclude_dirty
            || self.find_count_dirty
            || counting
        {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("打开文件").clicked() {
                self.open_dialog();
            }
            if let Some(doc) = &self.doc {
                ui.label(format!(
                    "{}    {}    {} 行",
                    self.file_name,
                    format_bytes(doc.len_bytes()),
                    doc.line_count()
                ));
            } else {
                ui.weak("打开日志，或把文件拖进窗口");
            }
            if self.loading || self.filtering || self.excluding {
                ui.spinner();
            }
        });

        ui.horizontal(|ui| {
            ui.label("查找");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.pattern)
                    .hint_text(if self.regex {
                        "正则，回车后在新标签打开"
                    } else {
                        "输入文本，回车后在新标签打开"
                    })
                    .desired_width(f32::INFINITY),
            );
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            if response.lost_focus() && enter && !self.pattern.is_empty() && self.doc.is_some() {
                response.request_focus();
                self.submit_search();
            }
        });

        ui.horizontal(|ui| {
            ui.label("去掉");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.exclude)
                    .hint_text("从当前结果去掉，多项用 | 分开")
                    .desired_width(f32::INFINITY),
            );
            if response.changed() {
                self.mark_exclude();
            }
        });

        ui.horizontal(|ui| {
            ui.label("高亮");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.find)
                    .hint_text("在当前结果里标出。回车跳到下一处")
                    .desired_width(f32::INFINITY),
            );
            if response.changed() {
                self.sync_find();
            }
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            let shift = ui.input(|input| input.modifiers.shift);
            if response.lost_focus() && enter && !shift && !self.find.is_empty() {
                response.request_focus();
                self.cycle_find(true);
            } else if response.has_focus() && enter && shift && !self.find.is_empty() {
                self.cycle_find(false);
            }
        });

        ui.horizontal(|ui| {
            if ui.checkbox(&mut self.regex, "正则").changed() {
                if !self.case_touched {
                    self.case_sensitive = self.regex;
                    self.mark_exclude();
                }
                self.sync_find();
            }
            ui.checkbox(&mut self.invert, "排除命中行");
            if ui.checkbox(&mut self.case_sensitive, "区分大小写").changed() {
                self.case_touched = true;
                self.sync_find();
                self.mark_exclude();
            }
            ui.checkbox(&mut self.line_numbers, "行号");
            ui.checkbox(&mut self.indent_context, "缩进上下文");
            ui.add(egui::DragValue::new(&mut self.before).range(0..=10_000));
            ui.label("前文");
            ui.add(egui::DragValue::new(&mut self.after).range(0..=10_000));
            ui.label("后文");
        });

        ui.horizontal(|ui| {
            if !self.error.is_empty() {
                ui.colored_label(egui::Color32::from_rgb(224, 108, 117), &self.error);
            } else if self.doc.is_some() {
                let shown = self.row_count();
                let mut status = format!("保留 {} 行，显示 {} 行", self.matched, shown);
                if let Some(elapsed) = self.elapsed {
                    status.push_str(&format!("，用时 {} ms", elapsed.as_millis()));
                }
                if self.filtering {
                    status.push_str("，正在过滤…");
                }
                if self.find_matcher.is_some() {
                    match self.find_total {
                        None => status.push_str("，高亮统计中…"),
                        Some(total) => {
                            if let Some(at) = find_position(&self.find_before, total, self.find_row)
                            {
                                status.push_str(&format!("，高亮 {at}/{total}"));
                            } else {
                                status.push_str(&format!("，高亮 {total} 处"));
                            }
                        }
                    }
                }
                ui.colored_label(egui::Color32::from_rgb(224, 161, 90), status);
            }
            ui.add_space(16.0);
            ui.add(egui::DragValue::new(&mut self.wrap_blanks).range(0..=100));
            ui.label("换行空行");
        });
        self.tab_bar(ui);
        ui.add_space(4.0);
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        if self.tabs.is_empty() {
            return;
        }
        ui.separator();
        let mut activate = None;
        let mut close = None;
        egui::ScrollArea::horizontal()
            .id_salt("result_tabs")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (index, tab) in self.tabs.iter().enumerate() {
                        let response = ui
                            .selectable_label(index == self.active, short_text(&tab.title, 24))
                            .on_hover_text(&tab.title);
                        if response.clicked() && index != self.active {
                            activate = Some(index);
                        }
                        if ui.small_button("×").clicked() {
                            close = Some(index);
                        }
                    }
                });
            });
        if let Some(index) = close {
            self.close_tab(index);
        } else if let Some(index) = activate {
            self.activate(index);
        }
    }

    fn results(&mut self, ui: &mut egui::Ui) {
        if self.doc.is_none() || self.row_count() == 0 {
            let response = ui.interact(
                ui.available_rect_before_wrap(),
                result_id(),
                egui::Sense::click(),
            );
            if response.clicked() {
                response.request_focus();
            }
            ui.centered_and_justified(|ui| {
                if self.doc.is_none() {
                    ui.vertical_centered(|ui| {
                        ui.label("把日志文件拖到这里，或点击「打开文件」");
                        ui.weak("也可以点这里后按 Ctrl+V，把剪贴板内容当作当前文本");
                    });
                } else {
                    ui.label(if self.active == 0 {
                        "文件是空的"
                    } else {
                        "没有匹配的行"
                    });
                }
            });
            return;
        }

        let tab_id = self.tabs.get(self.active).map(|tab| tab.id).unwrap_or(0);
        egui::ScrollArea::vertical()
            .id_salt(tab_id)
            .auto_shrink([false, false])
            .scroll_source(egui::containers::scroll_area::ScrollSource {
                drag: false,
                ..egui::containers::scroll_area::ScrollSource::ALL
            })
            .show_viewport(ui, |ui, viewport| {
                let ctx = ui.ctx().clone();
                self.ensure_wrap(&ctx, viewport.width());
                self.paint_visible(ui, viewport);
            });
    }

    fn ensure_wrap(&mut self, ctx: &egui::Context, width: f32) {
        let Some(doc) = self.doc.clone() else {
            return;
        };
        let width = width.max(1.0);
        let width_px = width.round() as i32;
        let pixels = (ctx.pixels_per_point() * 100.0).round() as u32;
        let fresh = self.wrap.as_ref().is_some_and(|layout| {
            layout.doc_id == self.doc_id
                && layout.stamp == self.rows_stamp
                && layout.width_px == width_px
                && layout.line_numbers == self.line_numbers
                && layout.pixels == pixels
                && layout.blanks == self.wrap_blanks
        });
        if fresh {
            return;
        }

        let digits = line_digits(doc.line_count());
        let font = monospace_font();
        let rows = self.rows.clone();
        let line_numbers = self.line_numbers;
        let wrap_blanks = self.wrap_blanks;
        let count = self.row_count();
        let (row_height, number_width, prefix) = ctx.fonts(|fonts| {
            let row_height = fonts.row_height(&font);
            let digit_width = fonts.glyph_width(&font, '0');
            let number_width = if line_numbers {
                digits as f32 * digit_width + NUMBER_GAP
            } else {
                0.0
            };
            let plain_width = (width - number_width).max(8.0);
            let indent_width = (plain_width - INDENT).max(8.0);
            let mut ascii = [0.0f32; 128];
            for (i, slot) in ascii.iter_mut().enumerate() {
                *slot = fonts.glyph_width(&font, char::from_u32(i as u32).unwrap_or(' '));
            }
            let mut extra = HashMap::<char, f32>::new();
            let mut prefix = Vec::with_capacity(count + 1);
            let mut y = 0.0;
            prefix.push(0.0);
            for index in 0..count {
                let Some((line_index, indent)) = row_of(&rows, index) else {
                    y += row_height + ROW_GAP;
                    prefix.push(y);
                    continue;
                };
                let text_width = if indent { indent_width } else { plain_width };
                let text = doc.line(line_index as usize);
                let lines = visual_line_count(text.as_ref(), text_width + 0.5, |ch| {
                    if (ch as u32) < 128 {
                        ascii[ch as usize]
                    } else {
                        *extra
                            .entry(ch)
                            .or_insert_with(|| fonts.glyph_width(&font, ch))
                    }
                });
                y += lines as f32 * row_height
                    + ROW_GAP
                    + trailing_blank_lines(lines, wrap_blanks) as f32 * row_height;
                prefix.push(y);
            }
            (row_height, number_width, prefix)
        });
        let plain_width = (width - number_width).max(8.0);
        self.wrap = Some(WrapLayout {
            doc_id: self.doc_id,
            stamp: self.rows_stamp,
            width_px,
            line_numbers,
            pixels,
            blanks: self.wrap_blanks,
            prefix,
            row_height,
            plain_width,
            indent_width: (plain_width - INDENT).max(8.0),
            number_width,
            digits,
        });
    }

    fn paint_visible(&mut self, ui: &mut egui::Ui, viewport: egui::Rect) {
        let Some(total) = self.wrap.as_ref().and_then(|layout| layout.prefix.last().copied())
        else {
            return;
        };
        ui.set_min_height(total);
        let count = self
            .wrap
            .as_ref()
            .map(|layout| layout.prefix.len().saturating_sub(1))
            .unwrap_or(0);
        if count == 0 {
            return;
        }
        self.interact_selection(ui);
        let start = self
            .wrap
            .as_ref()
            .map(|layout| row_at_y(&layout.prefix, viewport.min.y))
            .unwrap_or(0);
        self.visible_row = start;
        if let Some(row) = self.find_jump.take() {
            self.scroll_row_to_top(ui, row);
        }
        let mut y = self
            .wrap
            .as_ref()
            .map(|layout| layout.prefix[start])
            .unwrap_or(0.0);
        let content_top = ui.max_rect().top();
        let left = ui.max_rect().left();
        let mut index = start;
        while index < count && y < viewport.max.y + self.wrap.as_ref().map(|layout| layout.row_height).unwrap_or(0.0)
        {
            let (galley, number, indent, text_x) = self.row_galleys(ui, index);
            let text_height = galley.size().y;
            let row_height = self
                .wrap
                .as_ref()
                .map(|layout| layout.row_height)
                .unwrap_or(text_height);
            let extra = trailing_blank_lines(galley.rows.len() as u32, self.wrap_blanks) as f32
                * row_height;
            let height = text_height + ROW_GAP + extra;
            let top = content_top + y;
            if self.find_row == Some(index) {
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(left, top),
                        egui::vec2(ui.max_rect().width(), text_height.max(1.0)),
                    ),
                    0.0,
                    egui::Color32::from_rgba_unmultiplied(86, 196, 214, 40),
                );
            }
            let mut x = left;
            if indent {
                x += INDENT;
            }
            if let Some(number) = number {
                ui.painter().galley(
                    egui::pos2(x, top),
                    number,
                    ui.visuals().weak_text_color(),
                );
            }
            let mut galley = galley;
            if let Some((from, to)) = self.selection_on_row(index, galley.end().index) {
                let range = egui::text_selection::CCursorRange::two(
                    egui::text::CCursor::new(from),
                    egui::text::CCursor::new(to),
                );
                egui::text_selection::visuals::paint_text_selection(
                    &mut galley,
                    ui.visuals(),
                    &range,
                    None,
                );
            }
            ui.painter()
                .galley(egui::pos2(text_x, top), galley, egui::Color32::WHITE);
            self.note_height(index, height);
            y += height;
            index += 1;
        }
        if let Some(total) = self.wrap.as_ref().and_then(|layout| layout.prefix.last().copied()) {
            ui.set_min_height(total);
        }
    }

    fn row_galleys(
        &self,
        ui: &egui::Ui,
        index: usize,
    ) -> (
        std::sync::Arc<egui::Galley>,
        Option<std::sync::Arc<egui::Galley>>,
        bool,
        f32,
    ) {
        let layout = self.wrap.as_ref().expect("wrap layout");
        let (line_index, indent) = self.row_at(index).unwrap_or((0, false));
        let text = self
            .doc
            .as_ref()
            .map(|doc| doc.line(line_index as usize))
            .unwrap_or_default();
        let text_width = if indent {
            layout.indent_width
        } else {
            layout.plain_width
        };
        let filter_ranges = self
            .matcher
            .as_ref()
            .map(|matcher| matcher.hit_ranges(text.as_ref()))
            .unwrap_or_default();
        let find_ranges = self
            .find_matcher
            .as_ref()
            .map(|matcher| matcher.hit_ranges(text.as_ref()))
            .unwrap_or_default();
        let galley = ui.fonts(|fonts| {
            fonts.layout_job(highlight_job(
                text.as_ref(),
                &filter_ranges,
                &find_ranges,
                text_width,
            ))
        });
        let number = if self.line_numbers {
            let digits = layout.digits;
            Some(ui.fonts(|fonts| {
                fonts.layout_no_wrap(
                    format!("{:>digits$}", line_index + 1),
                    monospace_font(),
                    ui.visuals().weak_text_color(),
                )
            }))
        } else {
            None
        };
        let text_x = ui.max_rect().left()
            + if indent { INDENT } else { 0.0 }
            + if self.line_numbers {
                layout.number_width
            } else {
                0.0
            };
        (galley, number, indent, text_x)
    }

    fn scroll_row_to_top(&self, ui: &egui::Ui, row: usize) {
        let Some(layout) = &self.wrap else {
            return;
        };
        if row + 1 >= layout.prefix.len() {
            return;
        }
        let y = layout.prefix[row];
        let height = (layout.prefix[row + 1] - y).max(layout.row_height);
        let rect = egui::Rect::from_min_size(
            egui::pos2(ui.max_rect().left(), ui.max_rect().top() + y),
            egui::vec2(1.0, height),
        );
        ui.scroll_to_rect_animation(
            rect,
            Some(egui::Align::TOP),
            egui::style::ScrollAnimation::none(),
        );
    }

    fn note_height(&mut self, index: usize, height: f32) {
        let Some(layout) = &mut self.wrap else {
            return;
        };
        if index + 1 >= layout.prefix.len() {
            return;
        }
        let old = layout.prefix[index + 1] - layout.prefix[index];
        let delta = height - old;
        if delta.abs() <= 0.5 {
            return;
        }
        for y in &mut layout.prefix[index + 1..] {
            *y += delta;
        }
    }

    fn interact_selection(&mut self, ui: &mut egui::Ui) {
        let id = result_id();
        let response = ui.interact(ui.max_rect(), id, egui::Sense::click_and_drag());
        let pointer = response
            .interact_pointer_pos()
            .or_else(|| ui.input(|input| input.pointer.hover_pos()));
        if response.clicked() {
            response.request_focus();
            if let Some(pos) = pointer.and_then(|screen| self.text_pos_at(ui, screen)) {
                let shift = ui.input(|input| input.modifiers.shift);
                self.place_selection(pos, shift);
            }
        } else if response.drag_started() {
            response.request_focus();
            let shift = ui.input(|input| input.modifiers.shift);
            let origin = ui
                .input(|input| input.pointer.press_origin())
                .and_then(|screen| self.text_pos_at(ui, screen));
            let head = pointer.and_then(|screen| self.text_pos_at(ui, screen));
            if shift {
                if let Some(pos) = head.or(origin) {
                    self.place_selection(pos, true);
                }
            } else if let Some(anchor) = origin.or(head) {
                self.selection = Some(Selection {
                    anchor,
                    head: head.unwrap_or(anchor),
                });
            }
        } else if response.dragged() {
            if let Some(pos) = pointer.and_then(|screen| self.text_pos_at(ui, screen)) {
                match &mut self.selection {
                    Some(selection) => selection.head = pos,
                    None => self.place_selection(pos, false),
                }
            }
        }
    }

    fn text_pos_at(&self, ui: &egui::Ui, screen: egui::Pos2) -> Option<TextPos> {
        let layout = self.wrap.as_ref()?;
        let count = self.row_count();
        if count == 0 || layout.prefix.len() < 2 {
            return None;
        }
        let content_y = (screen.y - ui.max_rect().top()).max(0.0);
        let row = row_at_y(&layout.prefix, content_y).min(count - 1);
        let (galley, _, _, text_x) = self.row_galleys(ui, row);
        let local = egui::vec2(screen.x - text_x, content_y - layout.prefix[row]);
        Some(TextPos {
            row,
            cursor: galley.cursor_from_pos(local).index,
        })
    }

    fn place_selection(&mut self, pos: TextPos, shift: bool) {
        if shift {
            if let Some(selection) = &mut self.selection {
                selection.head = pos;
                return;
            }
        }
        self.selection = Some(Selection {
            anchor: pos,
            head: pos,
        });
    }

    fn select_all(&mut self) {
        let count = self.row_count();
        if count == 0 {
            self.selection = None;
            return;
        }
        self.selection = Some(Selection {
            anchor: TextPos { row: 0, cursor: 0 },
            head: TextPos {
                row: count - 1,
                cursor: self.line_chars(count - 1),
            },
        });
    }

    fn line_chars(&self, row: usize) -> usize {
        let Some(doc) = &self.doc else {
            return 0;
        };
        let Some((line, _)) = self.row_at(row) else {
            return 0;
        };
        doc.line(line as usize).chars().count()
    }

    fn selection_on_row(&self, row: usize, char_len: usize) -> Option<(usize, usize)> {
        let selection = self.selection?;
        let (start, end) = ordered_span(selection.anchor, selection.head);
        if row < start.row || row > end.row {
            return None;
        }
        let from = if row == start.row {
            start.cursor.min(char_len)
        } else {
            0
        };
        let to = if row == end.row {
            end.cursor.min(char_len)
        } else {
            char_len
        };
        if from >= to { None } else { Some((from, to)) }
    }

    fn selection_text(&self) -> Option<String> {
        let selection = self.selection?;
        let doc = self.doc.as_ref()?;
        let count = self.row_count();
        if count == 0 {
            return None;
        }
        let (start, end) = ordered_span(selection.anchor, selection.head);
        if start.row == end.row && start.cursor == end.cursor {
            return None;
        }
        let start_row = start.row.min(count - 1);
        let end_row = end.row.min(count - 1);
        let mut lines = Vec::with_capacity(end_row - start_row + 1);
        for row in start_row..=end_row {
            let (line, _) = self.row_at(row)?;
            lines.push(doc.line(line as usize).into_owned());
        }
        copy_lines(
            &lines,
            TextPos {
                row: 0,
                cursor: start.cursor,
            },
            TextPos {
                row: lines.len() - 1,
                cursor: end.cursor,
            },
        )
    }

    /// 结果区获得焦点时，用剪贴板文字换掉当前文本。
    fn paste_document(&mut self, text: String) {
        self.load_id += 1;
        self.filter_id += 1;
        self.doc_id = self.load_id;
        self.file_name = "剪贴板".to_owned();
        self.doc = Some(Arc::new(Document::from_bytes(text.into_bytes())));
        self.error.clear();
        self.loading = false;
        self.selection = None;
        self.reset_source_tab();
    }

    fn handle_result_keys(&mut self, ctx: &egui::Context) {
        let active = ctx.memory(|memory| memory.focused() == Some(result_id()));
        if !active {
            return;
        }
        let mut select_all = false;
        let mut copy = false;
        let mut paste = None;
        ctx.input(|input| {
            for event in &input.events {
                match event {
                    egui::Event::Copy => copy = true,
                    egui::Event::Paste(text) => paste = Some(text.clone()),
                    egui::Event::Key {
                        key: egui::Key::A,
                        pressed: true,
                        modifiers,
                        repeat: false,
                        ..
                    } if modifiers.command && !modifiers.shift => select_all = true,
                    _ => {}
                }
            }
        });
        if select_all {
            self.select_all();
        }
        if copy {
            if let Some(text) = self.selection_text() {
                ctx.copy_text(text);
            }
        }
        if let Some(text) = paste {
            self.paste_document(text);
        }
    }

    fn row_count(&self) -> usize {
        match &self.rows {
            Rows::None => 0,
            Rows::All => self.doc.as_ref().map(|doc| doc.line_count()).unwrap_or(0),
            Rows::Filtered(rows) => rows.len(),
        }
    }

    fn row_at(&self, index: usize) -> Option<(u32, bool)> {
        match &self.rows {
            Rows::None => None,
            Rows::All => Some((index as u32, false)),
            Rows::Filtered(rows) => rows.get(index).map(|row| (row.index, row.indent)),
        }
    }
}

impl eframe::App for LogApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.accept_drop(ctx);
        if ctx.input(|input| input.modifiers.command && input.key_pressed(egui::Key::O)) {
            self.open_dialog();
        }
        self.handle_result_keys(ctx);
        self.pump(ctx);
        egui::TopBottomPanel::top("controls").show(ctx, |ui| {
            self.controls(ui);
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            self.results(ui);
        });
    }
}

impl LogApp {
    fn accept_drop(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect::<Vec<_>>()
        });
        if let Some(path) = dropped.into_iter().next() {
            self.start_load(path);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Plain,
    Filter,
    Find,
}

fn highlight_job(
    text: &str,
    filter: &[(usize, usize)],
    find: &[(usize, usize)],
    max_width: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap = egui::text::TextWrapping {
        max_width,
        break_anywhere: true,
        overflow_character: None,
        ..Default::default()
    };
    let font = monospace_font();
    let plain = egui::TextFormat {
        font_id: font.clone(),
        color: egui::Color32::from_rgb(232, 237, 242),
        ..Default::default()
    };
    let filter_hit = egui::TextFormat {
        font_id: font.clone(),
        color: egui::Color32::from_rgb(28, 28, 28),
        background: egui::Color32::from_rgb(224, 161, 90),
        ..Default::default()
    };
    let find_hit = egui::TextFormat {
        font_id: font,
        color: egui::Color32::from_rgb(12, 28, 40),
        background: egui::Color32::from_rgb(86, 196, 214),
        ..Default::default()
    };
    for (start, end, mark) in mark_spans(text.len(), filter, find) {
        let format = match mark {
            Mark::Plain => plain.clone(),
            Mark::Filter => filter_hit.clone(),
            Mark::Find => find_hit.clone(),
        };
        job.append(&text[start..end], 0.0, format);
    }
    job
}

/// 把过滤命中和结果内搜索切成不重叠的片段。两处重叠时用搜索的颜色。
fn mark_spans(
    len: usize,
    filter: &[(usize, usize)],
    find: &[(usize, usize)],
) -> Vec<(usize, usize, Mark)> {
    if len == 0 {
        return Vec::new();
    }
    let mut points = Vec::with_capacity(2 + (filter.len() + find.len()) * 2);
    points.push(0);
    points.push(len);
    for &(start, end) in filter.iter().chain(find) {
        let start = start.min(len);
        let end = end.min(len);
        if start < end {
            points.push(start);
            points.push(end);
        }
    }
    points.sort_unstable();
    points.dedup();
    points
        .windows(2)
        .filter_map(|pair| {
            let (start, end) = (pair[0], pair[1]);
            if start >= end {
                return None;
            }
            let mark = if covers(find, start, end) {
                Mark::Find
            } else if covers(filter, start, end) {
                Mark::Filter
            } else {
                Mark::Plain
            };
            Some((start, end, mark))
        })
        .collect()
}

fn covers(ranges: &[(usize, usize)], start: usize, end: usize) -> bool {
    ranges.iter().any(|&(from, to)| from <= start && end <= to)
}

fn monospace_font() -> egui::FontId {
    egui::FontId::monospace(FONT_SIZE)
}

/// 用 `|` 分开的排除项。每一项按字面量匹配，空白项忽略。
fn exclusion_regex(text: &str) -> Option<String> {
    let mut parts = text
        .split('|')
        .map(str::trim)
        .filter(|part| !part.is_empty());
    let first = parts.next()?;
    let mut pattern = regex::escape(first);
    for part in parts {
        pattern.push('|');
        pattern.push_str(&regex::escape(part));
    }
    Some(pattern)
}

fn without_matches(doc: &Document, rows: &Rows, matcher: &Matcher) -> Vec<Row> {
    let keep = |index: u32| matcher.keeps(doc.line(index as usize).as_ref());
    match rows {
        Rows::None => Vec::new(),
        Rows::All => (0..doc.line_count())
            .filter(|index| keep(*index as u32))
            .map(|index| Row {
                index: index as u32,
                indent: false,
            })
            .collect(),
        Rows::Filtered(rows) => rows
            .iter()
            .copied()
            .filter(|row| keep(row.index))
            .collect(),
    }
}

fn row_of(rows: &Rows, index: usize) -> Option<(u32, bool)> {
    match rows {
        Rows::None => None,
        Rows::All => Some((index as u32, false)),
        Rows::Filtered(rows) => rows.get(index).map(|row| (row.index, row.indent)),
    }
}

/// 当前行上的第一处高亮是第几次匹配。这一行没有高亮时返回 `None`。
fn find_position(before: &[u32], total: u64, row: Option<usize>) -> Option<u64> {
    let row = row?;
    let prev = *before.get(row)? as u64;
    let next = before.get(row + 1).map(|count| *count as u64).unwrap_or(total);
    (next > prev).then_some(prev + 1)
}

/// 从 `start` 起按方向查找，走完一圈后回到开头。
fn step_hit(
    count: usize,
    start: usize,
    forward: bool,
    mut hit: impl FnMut(usize) -> bool,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let start = start % count;
    for step in 0..count {
        let index = if forward {
            (start + step) % count
        } else {
            (start + count - step) % count
        };
        if hit(index) {
            return Some(index);
        }
    }
    None
}

fn row_at_y(prefix: &[f32], y: f32) -> usize {
    if prefix.len() < 2 {
        return 0;
    }
    let mut lo = 0;
    let mut hi = prefix.len() - 2;
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if prefix[mid] <= y {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// 只有被折成多行的原文，才在最后一行后再空出这么多行。
fn trailing_blank_lines(visual_lines: u32, blanks: u32) -> u32 {
    if visual_lines > 1 { blanks } else { 0 }
}

/// 按字符宽度折行。一个字符即使比宽度更宽，也单独占一行。
fn visual_line_count(text: &str, max_width: f32, mut width_of: impl FnMut(char) -> f32) -> u32 {
    if text.is_empty() || max_width < 1.0 {
        return 1;
    }
    let mut lines = 1u32;
    let mut x = 0.0;
    for ch in text.chars() {
        let width = width_of(ch);
        if x > 0.0 && x + width > max_width {
            lines = lines.saturating_add(1);
            x = 0.0;
        }
        x += width;
    }
    lines
}

fn line_digits(line_count: usize) -> usize {
    let width = if line_count == 0 {
        1
    } else {
        (line_count.ilog10() as usize) + 1
    };
    width.max(5)
}

fn search_tab_title(pattern: &str, invert: bool) -> String {
    if invert {
        format!("排除 {pattern}")
    } else {
        pattern.to_owned()
    }
}

fn short_text(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn result_id() -> egui::Id {
    egui::Id::new("log_results")
}

fn ordered_span(anchor: TextPos, head: TextPos) -> (TextPos, TextPos) {
    if (anchor.row, anchor.cursor) <= (head.row, head.cursor) {
        (anchor, head)
    } else {
        (head, anchor)
    }
}

/// 按字符下标取出选区。中间行整行保留，行与行之间用换行隔开。
fn copy_lines(lines: &[impl AsRef<str>], anchor: TextPos, head: TextPos) -> Option<String> {
    if lines.is_empty() {
        return None;
    }
    let (start, end) = ordered_span(anchor, head);
    if start.row == end.row && start.cursor == end.cursor {
        return None;
    }
    let last = lines.len() - 1;
    let start_row = start.row.min(last);
    let end_row = end.row.min(last);
    if start_row > end_row {
        return None;
    }
    let mut out = String::new();
    for row in start_row..=end_row {
        let text = lines[row].as_ref();
        let len = text.chars().count();
        let from = if row == start.row {
            start.cursor.min(len)
        } else {
            0
        };
        let to = if row == end.row {
            end.cursor.min(len)
        } else {
            len
        };
        if row != start_row {
            out.push('\n');
        }
        if to > from {
            out.extend(text.chars().skip(from).take(to - from));
        }
    }
    Some(out)
}

fn format_bytes(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn load_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\simhei.ttf") {
        fonts.font_data.insert(
            "cjk".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "cjk".to_owned());
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .push("cjk".to_owned());
    }
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts.font_data.insert(
            "consolas".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .insert(0, "consolas".to_owned());
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::{
        copy_lines, exclusion_regex, find_position, mark_spans, row_at_y, search_tab_title, short_text,
        step_hit,
        trailing_blank_lines, visual_line_count,
        without_matches, Mark, Rows, TextPos,
    };
    use logfilter::{Document, Matcher, Row, SearchKind};
    use std::sync::Arc;

    #[test]
    fn search_tabs_keep_the_query_text_on_the_new_tab() {
        assert_eq!(search_tab_title("ERROR", false), "ERROR");
        assert_eq!(search_tab_title("ERROR", true), "排除 ERROR");
        assert_eq!(short_text("原文", 24), "原文");
        assert_eq!(short_text("1234567890123456789012345", 24), "123456789012345678901234…");
    }

    #[test]
    fn wrapped_lines_keep_blank_rows_after_the_last_visual_line() {
        assert_eq!(trailing_blank_lines(1, 3), 0);
        assert_eq!(trailing_blank_lines(2, 1), 1);
        assert_eq!(trailing_blank_lines(4, 0), 0);
    }

    #[test]
    fn wraps_a_line_that_does_not_fit() {
        let width = |_| 2.0;
        assert_eq!(visual_line_count("", 10.0, width), 1);
        assert_eq!(visual_line_count("ab", 4.0, width), 1);
        assert_eq!(visual_line_count("abc", 4.0, width), 2);
        assert_eq!(visual_line_count("W", 1.0, |_| 8.0), 1);
    }

    #[test]
    fn find_highlight_covers_overlap_with_the_filter() {
        let spans = mark_spans(8, &[(0, 4)], &[(2, 6)]);
        assert_eq!(
            spans,
            vec![
                (0, 2, Mark::Filter),
                (2, 4, Mark::Find),
                (4, 6, Mark::Find),
                (6, 8, Mark::Plain),
            ]
        );
    }

    #[test]
    fn exclusion_terms_are_literal_and_split_on_bar() {
        assert_eq!(exclusion_regex("").as_deref(), None);
        assert_eq!(exclusion_regex("  |  ").as_deref(), None);
        assert_eq!(exclusion_regex("a | b").as_deref(), Some("a|b"));
        assert_eq!(exclusion_regex("a.b|c*").as_deref(), Some(r"a\.b|c\*"));
    }

    #[test]
    fn exclusion_drops_matching_rows_from_the_current_result() {
        let doc = Document::from_bytes(b"keep\nDEBUG noise\nkeep trace\n".to_vec());
        let rows = Rows::Filtered(Arc::new(vec![
            Row {
                index: 0,
                indent: false,
            },
            Row {
                index: 1,
                indent: true,
            },
            Row {
                index: 2,
                indent: false,
            },
        ]));
        let pattern = exclusion_regex("debug|trace").unwrap();
        let matcher = Matcher::new(&pattern, SearchKind::Regex, false, true).unwrap();
        assert_eq!(
            without_matches(&doc, &rows, &matcher),
            vec![Row {
                index: 0,
                indent: false,
            }]
        );
    }

    #[test]
    fn find_position_is_the_first_hit_on_the_current_row() {
        let before = [0, 2, 2, 2];
        assert_eq!(find_position(&before, 5, Some(0)), Some(1));
        assert_eq!(find_position(&before, 5, Some(1)), None);
        assert_eq!(find_position(&before, 5, Some(3)), Some(3));
        assert_eq!(find_position(&before, 5, None), None);
    }

    #[test]
    fn find_next_wraps_around_the_result_list() {
        let hits = [false, true, false, true];
        assert_eq!(step_hit(4, 0, true, |index| hits[index]), Some(1));
        assert_eq!(step_hit(4, 2, true, |index| hits[index]), Some(3));
        assert_eq!(step_hit(4, 4, true, |index| hits[index]), Some(1));
        assert_eq!(step_hit(4, 0, false, |index| hits[index]), Some(3));
        assert_eq!(step_hit(0, 0, true, |_| true), None);
    }

    #[test]
    fn copy_keeps_a_character_span_across_lines() {
        let lines = ["alpha", "中文", "gamma"];
        let anchor = TextPos { row: 0, cursor: 2 };
        let head = TextPos { row: 2, cursor: 3 };
        assert_eq!(
            copy_lines(&lines, anchor, head).as_deref(),
            Some("pha\n中文\ngam")
        );
        assert_eq!(
            copy_lines(&lines, head, anchor).as_deref(),
            Some("pha\n中文\ngam")
        );
        assert_eq!(
            copy_lines(
                &lines,
                TextPos { row: 1, cursor: 1 },
                TextPos { row: 1, cursor: 2 }
            )
            .as_deref(),
            Some("文")
        );
        assert!(copy_lines(&lines, anchor, anchor).is_none());
    }

    #[test]
    fn row_at_y_finds_the_row_under_the_scroll_offset() {
        let prefix = [0.0, 10.0, 30.0, 40.0];
        assert_eq!(row_at_y(&prefix, 0.0), 0);
        assert_eq!(row_at_y(&prefix, 10.0), 1);
        assert_eq!(row_at_y(&prefix, 29.0), 1);
        assert_eq!(row_at_y(&prefix, 40.0), 2);
    }
}
