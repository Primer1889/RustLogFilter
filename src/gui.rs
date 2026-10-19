use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use logfilter::{filter_document, Document, FilterOptions, Matcher, Row, SearchKind};

const ROW_HEIGHT: f32 = 18.0;

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_title("日志过滤"),
        ..Default::default()
    };
    eframe::run_native(
        "日志过滤",
        options,
        Box::new(|cc| Ok(Box::new(LogApp::new(cc)))),
    )
}

struct LogApp {
    pattern: String,
    regex: bool,
    invert: bool,
    case_sensitive: bool,
    case_touched: bool,
    line_numbers: bool,
    indent_context: bool,
    before: u32,
    after: u32,
    doc: Option<Arc<Document>>,
    doc_id: u64,
    file_name: String,
    rows: Rows,
    matched: u64,
    matcher: Option<Matcher>,
    error: String,
    elapsed: Option<Duration>,
    filtering: bool,
    loading: bool,
    inputs_dirty: bool,
    dirty_at: Instant,
    load_rx: Option<Receiver<LoadDone>>,
    filter_rx: Option<Receiver<FilterDone>>,
    load_id: u64,
    filter_id: u64,
}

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

impl LogApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        load_fonts(&cc.egui_ctx);
        Self {
            pattern: String::new(),
            regex: false,
            invert: false,
            case_sensitive: false,
            case_touched: false,
            line_numbers: true,
            indent_context: false,
            before: 0,
            after: 0,
            doc: None,
            doc_id: 0,
            file_name: String::new(),
            rows: Rows::None,
            matched: 0,
            matcher: None,
            error: String::new(),
            elapsed: None,
            filtering: false,
            loading: false,
            inputs_dirty: false,
            dirty_at: Instant::now(),
            load_rx: None,
            filter_rx: None,
            load_id: 0,
            filter_id: 0,
        }
    }

    fn mark_dirty(&mut self) {
        self.inputs_dirty = true;
        self.dirty_at = Instant::now();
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

    fn request_filter(&mut self) {
        let Some(doc) = self.doc.clone() else {
            return;
        };
        self.filter_id += 1;
        let id = self.filter_id;
        let doc_id = self.doc_id;
        if self.pattern.is_empty() {
            self.rows = Rows::All;
            self.matched = doc.line_count() as u64;
            self.matcher = None;
            self.error.clear();
            self.elapsed = Some(Duration::ZERO);
            self.filtering = false;
            return;
        }

        self.filtering = true;
        let pattern = self.pattern.clone();
        let regex = self.regex;
        let invert = self.invert;
        let case_sensitive = self.case_sensitive;
        let before = self.before as usize;
        let after = self.after as usize;
        let indent_context = self.indent_context;
        let (tx, rx) = mpsc::channel();
        self.filter_rx = Some(rx);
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
                            self.inputs_dirty = false;
                            self.request_filter();
                        }
                        Err(err) => {
                            self.error = format!("无法读取文件：{err}");
                            self.doc = None;
                            self.rows = Rows::None;
                        }
                    }
                }
            }
        }

        if let Some(rx) = &self.filter_rx {
            if let Ok(done) = rx.try_recv() {
                if done.id == self.filter_id && done.doc_id == self.doc_id {
                    self.filtering = false;
                    self.elapsed = Some(done.elapsed);
                    match done.result {
                        Ok(output) => {
                            self.matched = output.matched;
                            self.rows = Rows::Filtered(Arc::new(output.rows));
                            self.matcher = Some(output.matcher);
                            self.error.clear();
                        }
                        Err(err) => {
                            self.error = err;
                            self.rows = Rows::Filtered(Arc::new(Vec::new()));
                            self.matched = 0;
                            self.matcher = None;
                        }
                    }
                }
            }
        }

        if self.inputs_dirty && self.dirty_at.elapsed() >= Duration::from_millis(120) {
            self.inputs_dirty = false;
            self.request_filter();
        }
        if self.loading || self.filtering || self.inputs_dirty {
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
            if self.loading || self.filtering {
                ui.spinner();
            }
        });

        ui.horizontal(|ui| {
            ui.label("查找");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.pattern)
                    .hint_text(if self.regex {
                        "正则，例如 ERROR|FATAL"
                    } else {
                        "要查找的文本"
                    })
                    .desired_width(f32::INFINITY),
            );
            if response.changed() {
                self.mark_dirty();
            }
        });

        ui.horizontal(|ui| {
            if ui.checkbox(&mut self.regex, "正则").changed() {
                if !self.case_touched {
                    self.case_sensitive = self.regex;
                }
                self.mark_dirty();
            }
            if ui.checkbox(&mut self.invert, "排除命中行").changed() {
                self.mark_dirty();
            }
            if ui.checkbox(&mut self.case_sensitive, "区分大小写").changed() {
                self.case_touched = true;
                self.mark_dirty();
            }
            ui.checkbox(&mut self.line_numbers, "行号");
            if ui.checkbox(&mut self.indent_context, "缩进上下文").changed() {
                self.mark_dirty();
            }
            if ui
                .add(egui::DragValue::new(&mut self.before).range(0..=10_000))
                .changed()
            {
                self.mark_dirty();
            }
            ui.label("前文");
            if ui
                .add(egui::DragValue::new(&mut self.after).range(0..=10_000))
                .changed()
            {
                self.mark_dirty();
            }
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
                ui.colored_label(egui::Color32::from_rgb(224, 161, 90), status);
            }
        });
        ui.add_space(4.0);
    }

    fn results(&mut self, ui: &mut egui::Ui) {
        if self.doc.is_none() {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.label("把日志文件拖到这里，或点击「打开文件」");
                    ui.weak("文件在内存里按行索引，窗口只绘制看得见的行");
                });
            });
            return;
        }
        if self.row_count() == 0 {
            ui.centered_and_justified(|ui| {
                ui.label(if self.pattern.is_empty() {
                    "文件是空的"
                } else {
                    "没有匹配的行"
                });
            });
            return;
        }

        let digits = line_digits(self.doc.as_ref().map(|doc| doc.line_count()).unwrap_or(1));
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show_rows(ui, ROW_HEIGHT, self.row_count(), |ui, range| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                for index in range {
                    self.paint_row(ui, index, digits);
                }
            });
    }

    fn paint_row(&self, ui: &mut egui::Ui, row_index: usize, digits: usize) {
        let Some((line_index, indent)) = self.row_at(row_index) else {
            return;
        };
        let Some(doc) = &self.doc else {
            return;
        };
        let text = doc.line(line_index as usize);
        ui.horizontal(|ui| {
            if indent {
                ui.add_space(16.0);
            }
            if self.line_numbers {
                ui.label(
                    egui::RichText::new(format!("{:>digits$}", line_index + 1))
                        .monospace()
                        .weak(),
                );
            }
            let ranges = self
                .matcher
                .as_ref()
                .map(|matcher| matcher.hit_ranges(text.as_ref()))
                .unwrap_or_default();
            if ranges.is_empty() {
                ui.add(
                    egui::Label::new(egui::RichText::new(text.as_ref()).monospace())
                        .wrap_mode(egui::TextWrapMode::Extend),
                );
            } else {
                ui.add(
                    egui::Label::new(highlight_job(text.as_ref(), &ranges))
                        .wrap_mode(egui::TextWrapMode::Extend),
                );
            }
        });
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

fn highlight_job(text: &str, ranges: &[(usize, usize)]) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let font = egui::FontId::monospace(14.0);
    let plain = egui::TextFormat {
        font_id: font.clone(),
        color: egui::Color32::from_rgb(232, 237, 242),
        ..Default::default()
    };
    let hit = egui::TextFormat {
        font_id: font,
        color: egui::Color32::from_rgb(28, 28, 28),
        background: egui::Color32::from_rgb(224, 161, 90),
        ..Default::default()
    };
    let mut cursor = 0;
    for &(start, end) in ranges {
        if start > cursor && start <= text.len() {
            job.append(&text[cursor..start], 0.0, plain.clone());
        }
        if end > start && end <= text.len() {
            job.append(&text[start..end], 0.0, hit.clone());
        }
        cursor = end;
    }
    if cursor < text.len() {
        job.append(&text[cursor..], 0.0, plain);
    }
    job
}

fn line_digits(line_count: usize) -> usize {
    let width = if line_count == 0 {
        1
    } else {
        (line_count.ilog10() as usize) + 1
    };
    width.max(5)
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
