#![cfg_attr(windows, windows_subsystem = "windows")]

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;

mod shell;

use logfilter::{
    case_sensitive, filter_reader, parse_context_spec, resolve_context, FilterOptions, Matcher,
    SearchKind,
};

#[derive(Parser)]
#[command(
    name = "logfilter",
    version,
    about = "打开原生窗口搜索、过滤日志；带上查找内容时改为命令行过滤"
)]
struct Cli {
    /// 要匹配的文本。省略则打开窗口
    pattern: Option<String>,

    /// 日志文件。省略或写成 - 时从标准输入读取
    #[arg(value_name = "FILE")]
    files: Vec<PathBuf>,

    /// 把 PATTERN 当作正则表达式（Rust regex 语法，逐行匹配）
    #[arg(short = 'e', long = "regex")]
    regex: bool,

    /// 排除匹配行，只保留不匹配的行
    #[arg(short = 'v', long = "invert")]
    invert: bool,

    /// 忽略大小写
    #[arg(short = 'i', long = "ignore-case", conflicts_with = "case_sensitive")]
    ignore_case: bool,

    /// 区分大小写。字面量搜索默认忽略大小写，正则默认区分大小写
    #[arg(short = 's', long = "case-sensitive")]
    case_sensitive: bool,

    /// 输出 1-based 行号，宽度至少 5
    #[arg(short = 'n', long = "line-number")]
    line_number: bool,

    /// 同时保留匹配行前后各 N 行，也可写成 before:after
    #[arg(short = 'C', long = "context", value_name = "N", value_parser = parse_context_arg)]
    context: Option<(usize, usize)>,

    /// 保留匹配行之前的 N 行，覆盖 -C 的前侧
    #[arg(short = 'B', long = "before-context", value_name = "N")]
    before_context: Option<usize>,

    /// 保留匹配行之后的 N 行，覆盖 -C 的后侧
    #[arg(short = 'A', long = "after-context", value_name = "N")]
    after_context: Option<usize>,

    /// 每个匹配单独成块，上下文缩进显示在匹配行下方
    #[arg(long = "indent-context")]
    indent_context: bool,

    /// --indent-context 使用的空格数
    #[arg(long = "indent", default_value_t = 4, value_name = "N")]
    indent: usize,

    /// 两组不连续的结果之间打印这个分隔符
    #[arg(long = "separator", value_name = "TEXT")]
    separator: Option<String>,

    /// 只统计保留行的数量，不输出内容
    #[arg(short = 'c', long = "count")]
    count: bool,

    /// 把结果写入文件，而不是标准输出
    #[arg(short = 'o', long = "output", value_name = "FILE")]
    output: Option<PathBuf>,
}

fn main() -> ExitCode {
    // 窗口程序默认没有控制台。从已有终端做命令行过滤时，再挂回那个终端。
    #[cfg(windows)]
    attach_parent_console();
    let cli = Cli::parse();
    if cli.pattern.is_none() {
        if let Err(err) = shell::run() {
            eprintln!("logfilter: {err}");
            return ExitCode::from(2);
        }
        return ExitCode::SUCCESS;
    }
    finish(run(cli))
}

#[cfg(windows)]
fn attach_parent_console() {
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;

    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const OPEN_EXISTING: u32 = 3;
    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;

    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn SetStdHandle(n_std_handle: u32, handle: *mut c_void) -> i32;
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *mut c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
    }

    fn open_console(path: &str, access: u32) -> *mut c_void {
        let mut wide: Vec<u16> = OsStr::new(path).encode_wide().collect();
        wide.push(0);
        unsafe {
            CreateFileW(
                wide.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        }
    }

    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return;
        }
        let input = open_console("CONIN$", GENERIC_READ);
        let output = open_console("CONOUT$", GENERIC_WRITE);
        let error = open_console("CONOUT$", GENERIC_WRITE);
        if !input.is_null() && input as isize != -1 {
            SetStdHandle(STD_INPUT_HANDLE, input);
        }
        if !output.is_null() && output as isize != -1 {
            SetStdHandle(STD_OUTPUT_HANDLE, output);
        }
        if !error.is_null() && error as isize != -1 {
            SetStdHandle(STD_ERROR_HANDLE, error);
        }
    }
}

fn finish(result: Result<u8, Box<dyn std::error::Error>>) -> ExitCode {
    match result {
        Ok(0) => ExitCode::SUCCESS,
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            eprintln!("logfilter: {err}");
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<u8, Box<dyn std::error::Error>> {
    let pattern = cli.pattern.clone().unwrap_or_default();
    let kind = if cli.regex {
        SearchKind::Regex
    } else {
        SearchKind::Literal
    };
    let matcher = Matcher::new(
        &pattern,
        kind,
        case_sensitive(kind, cli.ignore_case, cli.case_sensitive),
        cli.invert,
    )?;
    let (before_context, after_context) =
        resolve_context(cli.context, cli.before_context, cli.after_context);

    let inputs = if cli.files.is_empty() {
        vec![Input::Stdin]
    } else {
        cli.files
            .iter()
            .map(|path| {
                if path.as_os_str() == "-" {
                    Input::Stdin
                } else {
                    Input::File(path.clone())
                }
            })
            .collect()
    };
    let multiple = inputs.len() > 1;

    let mut writer = open_writer(cli.output.as_deref())?;
    let mut total_matched = 0u64;

    for input in &inputs {
        let mut opts = FilterOptions {
            before_context,
            after_context,
            line_numbers: cli.line_number,
            indent_context: cli.indent_context,
            indent_width: cli.indent,
            separator: cli.separator.clone(),
            prefix: None,
            count_only: cli.count,
        };
        if multiple && !cli.count {
            opts.prefix = Some(input.label());
        }

        let matched = match input {
            Input::Stdin => filter_reader(io::stdin().lock(), &matcher, &opts, &mut writer)?,
            Input::File(path) => {
                let file = File::open(path).map_err(|err| {
                    io::Error::new(err.kind(), format!("{}: {err}", path.display()))
                })?;
                filter_reader(BufReader::new(file), &matcher, &opts, &mut writer)?
            }
        };
        total_matched += matched;

        if cli.count {
            if multiple {
                writeln!(writer, "{}:{matched}", input.label())?;
            } else {
                writeln!(writer, "{matched}")?;
            }
        }
    }

    writer.flush()?;
    Ok(if total_matched > 0 { 0 } else { 1 })
}

enum Input {
    Stdin,
    File(PathBuf),
}

impl Input {
    fn label(&self) -> String {
        match self {
            Input::Stdin => "(stdin)".to_string(),
            Input::File(path) => path.display().to_string(),
        }
    }
}

fn parse_context_arg(text: &str) -> Result<(usize, usize), ArgError> {
    parse_context_spec(text).map_err(ArgError)
}

#[derive(Debug)]
struct ArgError(String);

impl std::fmt::Display for ArgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ArgError {}

fn open_writer(path: Option<&Path>) -> io::Result<Box<dyn Write>> {
    match path {
        Some(path) => Ok(Box::new(BufWriter::new(File::create(path)?))),
        None => Ok(Box::new(BufWriter::new(io::stdout()))),
    }
}
