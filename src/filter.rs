use std::collections::VecDeque;
use std::io::{self, BufRead, Write};

use crate::Matcher;

/// 过滤输出的控制项。上下文为 0 时只输出保留行。
#[derive(Clone, Debug)]
pub struct FilterOptions {
    pub before_context: usize,
    pub after_context: usize,
    /// 行号从 1 开始，宽度至少 5，和 Filter Lines 的 `lineNumbers` 一致。
    pub line_numbers: bool,
    /// 为真时，每个保留行单独成块，上下文缩进在它下面，重叠部分不合并。
    pub indent_context: bool,
    pub indent_width: usize,
    /// 平铺模式下，两组不连续的输出之间打印的分隔符。
    pub separator: Option<String>,
    /// 多文件时加在每一行前面，例如 `app.log`。
    pub prefix: Option<String>,
    /// 只统计保留行，不写出上下文。
    pub count_only: bool,
}

impl Default for FilterOptions {
    fn default() -> Self {
        Self {
            before_context: 0,
            after_context: 0,
            line_numbers: false,
            indent_context: false,
            indent_width: 4,
            separator: None,
            prefix: None,
            count_only: false,
        }
    }
}

/// 过滤一组已经拆好的行，返回保留行（不含纯上下文行）的数量。
pub fn filter_lines<I, W>(
    lines: I,
    matcher: &Matcher,
    opts: &FilterOptions,
    out: W,
) -> io::Result<u64>
where
    I: IntoIterator<Item = String>,
    W: Write,
{
    if opts.count_only {
        let matched = lines
            .into_iter()
            .filter(|line| matcher.keeps(line))
            .count();
        return Ok(matched as u64);
    }

    if use_indent(opts) {
        filter_indented(lines, matcher, opts, out)
    } else {
        filter_flat(lines, matcher, opts, out)
    }
}

/// 从读者按行过滤。非法 UTF-8 字节会替换为 U+FFFD，不中断整份日志。
pub fn filter_reader<R, W>(
    reader: R,
    matcher: &Matcher,
    opts: &FilterOptions,
    mut out: W,
) -> io::Result<u64>
where
    R: BufRead,
    W: Write,
{
    if opts.count_only {
        let mut matched = 0u64;
        for line in (LossyLines {
            reader,
            buf: Vec::new(),
        }) {
            if matcher.keeps(&line?) {
                matched += 1;
            }
        }
        return Ok(matched);
    }

    let lines = LossyLines {
        reader,
        buf: Vec::new(),
    };
    let mut matched = 0u64;
    if use_indent(opts) {
        let mut filter = IndentFilter::new(matcher, opts, &mut out);
        for line in lines {
            matched += filter.push(line?)?;
        }
        filter.finish()?;
    } else {
        let mut filter = FlatFilter::new(matcher, opts, &mut out);
        for line in lines {
            matched += filter.push(line?)?;
        }
    }
    Ok(matched)
}

struct LossyLines<R> {
    reader: R,
    buf: Vec<u8>,
}

impl<R: BufRead> Iterator for LossyLines<R> {
    type Item = io::Result<String>;

    fn next(&mut self) -> Option<Self::Item> {
        self.buf.clear();
        match self.reader.read_until(b'\n', &mut self.buf) {
            Ok(0) => None,
            Ok(_) => {
                if self.buf.last() == Some(&b'\n') {
                    self.buf.pop();
                }
                if self.buf.last() == Some(&b'\r') {
                    self.buf.pop();
                }
                Some(Ok(String::from_utf8_lossy(&self.buf).into_owned()))
            }
            Err(err) => Some(Err(err)),
        }
    }
}

fn use_indent(opts: &FilterOptions) -> bool {
    opts.indent_context && opts.before_context + opts.after_context > 0
}

fn write_line<W: Write>(
    out: &mut W,
    opts: &FilterOptions,
    line_number: usize,
    text: &str,
    indent: bool,
) -> io::Result<()> {
    if let Some(prefix) = &opts.prefix {
        write!(out, "{prefix}:")?;
    }
    if indent {
        for _ in 0..opts.indent_width {
            write!(out, " ")?;
        }
    }
    if opts.line_numbers {
        write!(out, "{line_number:>5}: ")?;
    }
    write!(out, "{text}\n")?;
    Ok(())
}

fn write_separator<W: Write>(out: &mut W, opts: &FilterOptions) -> io::Result<()> {
    let Some(separator) = &opts.separator else {
        return Ok(());
    };
    if let Some(prefix) = &opts.prefix {
        write!(out, "{prefix}:")?;
    }
    write!(out, "{separator}\n")?;
    Ok(())
}

struct FlatFilter<'a, W> {
    matcher: &'a Matcher,
    opts: &'a FilterOptions,
    out: W,
    before: VecDeque<(usize, String)>,
    last_emitted: isize,
    emit_through: Option<usize>,
    index: usize,
}

impl<'a, W: Write> FlatFilter<'a, W> {
    fn new(matcher: &'a Matcher, opts: &'a FilterOptions, out: W) -> Self {
        Self {
            matcher,
            opts,
            out,
            before: VecDeque::new(),
            last_emitted: -1,
            emit_through: None,
            index: 0,
        }
    }

    /// 处理一行。返回 1 表示这一行本身被保留。
    fn push(&mut self, line: String) -> io::Result<u64> {
        let idx = self.index;
        self.index += 1;
        let keep = self.matcher.keeps(&line);
        let mut matched = 0u64;

        if keep {
            matched = 1;
            let start = idx.saturating_sub(self.opts.before_context);
            while let Some((front_idx, _)) = self.before.front() {
                if *front_idx < start || (*front_idx as isize) <= self.last_emitted {
                    self.before.pop_front();
                } else {
                    break;
                }
            }
            while let Some((front_idx, front_text)) = self.before.pop_front() {
                self.emit(front_idx, &front_text)?;
            }
            if (idx as isize) > self.last_emitted {
                self.emit(idx, &line)?;
            }
            let through = idx.saturating_add(self.opts.after_context);
            self.emit_through = Some(self.emit_through.map_or(through, |end| end.max(through)));
        } else if self.emit_through.is_some_and(|end| idx <= end) && (idx as isize) > self.last_emitted
        {
            self.emit(idx, &line)?;
        }

        if self.opts.before_context > 0 {
            self.before.push_back((idx, line));
            while self.before.len() > self.opts.before_context {
                self.before.pop_front();
            }
        }
        Ok(matched)
    }

    fn emit(&mut self, idx: usize, text: &str) -> io::Result<()> {
        if self.last_emitted >= 0 && idx as isize > self.last_emitted + 1 {
            write_separator(&mut self.out, self.opts)?;
        }
        write_line(&mut self.out, self.opts, idx + 1, text, false)?;
        self.last_emitted = idx as isize;
        Ok(())
    }
}

fn filter_flat<I, W>(lines: I, matcher: &Matcher, opts: &FilterOptions, out: W) -> io::Result<u64>
where
    I: IntoIterator<Item = String>,
    W: Write,
{
    let mut filter = FlatFilter::new(matcher, opts, out);
    let mut matched = 0u64;
    for line in lines {
        matched += filter.push(line)?;
    }
    Ok(matched)
}

struct PendingBlock {
    match_idx: usize,
    match_text: String,
    before: Vec<(usize, String)>,
    after_needed: usize,
    after: Vec<(usize, String)>,
}

struct IndentFilter<'a, W> {
    matcher: &'a Matcher,
    opts: &'a FilterOptions,
    out: W,
    before: VecDeque<(usize, String)>,
    pending: VecDeque<PendingBlock>,
    last_window_end: Option<usize>,
    index: usize,
}

impl<'a, W: Write> IndentFilter<'a, W> {
    fn new(matcher: &'a Matcher, opts: &'a FilterOptions, out: W) -> Self {
        Self {
            matcher,
            opts,
            out,
            before: VecDeque::new(),
            pending: VecDeque::new(),
            last_window_end: None,
            index: 0,
        }
    }

    fn push(&mut self, line: String) -> io::Result<u64> {
        let idx = self.index;
        self.index += 1;

        for block in &mut self.pending {
            if idx > block.match_idx && block.after.len() < block.after_needed {
                block.after.push((idx, line.clone()));
            }
        }
        self.emit_ready()?;

        let matched = if self.matcher.keeps(&line) {
            self.pending.push_back(PendingBlock {
                match_idx: idx,
                match_text: line.clone(),
                before: self.before.iter().cloned().collect(),
                after_needed: self.opts.after_context,
                after: Vec::new(),
            });
            self.emit_ready()?;
            1
        } else {
            0
        };

        if self.opts.before_context > 0 {
            self.before.push_back((idx, line));
            while self.before.len() > self.opts.before_context {
                self.before.pop_front();
            }
        }
        Ok(matched)
    }

    fn finish(&mut self) -> io::Result<()> {
        while let Some(block) = self.pending.pop_front() {
            self.emit_block(block)?;
        }
        Ok(())
    }

    fn emit_ready(&mut self) -> io::Result<()> {
        while self
            .pending
            .front()
            .is_some_and(|block| block.after.len() == block.after_needed)
        {
            let block = self.pending.pop_front().expect("front was ready");
            self.emit_block(block)?;
        }
        Ok(())
    }

    fn emit_block(&mut self, block: PendingBlock) -> io::Result<()> {
        let start = block
            .before
            .first()
            .map(|(idx, _)| *idx)
            .unwrap_or(block.match_idx);
        if self.last_window_end.is_some_and(|end| start > end + 1) {
            write_separator(&mut self.out, self.opts)?;
        }

        write_line(
            &mut self.out,
            self.opts,
            block.match_idx + 1,
            &block.match_text,
            false,
        )?;

        let window_len = block.before.len() + 1 + block.after.len();
        if window_len > 1 {
            for (idx, text) in &block.before {
                write_line(&mut self.out, self.opts, idx + 1, text, true)?;
            }
            write_line(
                &mut self.out,
                self.opts,
                block.match_idx + 1,
                &block.match_text,
                true,
            )?;
            for (idx, text) in &block.after {
                write_line(&mut self.out, self.opts, idx + 1, text, true)?;
            }
        }

        let end = block
            .after
            .last()
            .map(|(idx, _)| *idx)
            .unwrap_or(block.match_idx);
        self.last_window_end = Some(end);
        Ok(())
    }
}

fn filter_indented<I, W>(lines: I, matcher: &Matcher, opts: &FilterOptions, out: W) -> io::Result<u64>
where
    I: IntoIterator<Item = String>,
    W: Write,
{
    let mut filter = IndentFilter::new(matcher, opts, out);
    let mut matched = 0u64;
    for line in lines {
        matched += filter.push(line)?;
    }
    filter.finish()?;
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Matcher, SearchKind};

    const MORE_NUMBERS: &str = "0\n1\n2\n2\n2\n3\n4\n5\n6\n2\n4";

    fn render(
        input: &str,
        pattern: &str,
        kind: SearchKind,
        case_sensitive: bool,
        invert: bool,
        opts: FilterOptions,
    ) -> (String, u64) {
        let matcher = Matcher::new(pattern, kind, case_sensitive, invert).unwrap();
        let mut buf = Vec::new();
        let matched = filter_lines(
            input.lines().map(str::to_string),
            &matcher,
            &opts,
            &mut buf,
        )
        .unwrap();
        (String::from_utf8(buf).unwrap(), matched)
    }

    fn flat(before: usize, after: usize) -> FilterOptions {
        FilterOptions {
            before_context: before,
            after_context: after,
            ..FilterOptions::default()
        }
    }

    #[test]
    fn include_string_with_symmetric_context() {
        let (text, matched) = render(
            MORE_NUMBERS,
            "2",
            SearchKind::Literal,
            true,
            false,
            flat(1, 1),
        );
        assert_eq!(text, "1\n2\n2\n2\n3\n6\n2\n4\n");
        assert_eq!(matched, 4);
    }

    #[test]
    fn leading_and_trailing_context_are_independent() {
        let (before, _) = render(
            MORE_NUMBERS,
            "2",
            SearchKind::Literal,
            true,
            false,
            flat(1, 0),
        );
        assert_eq!(before, "1\n2\n2\n2\n6\n2\n");

        let (after, _) = render(
            MORE_NUMBERS,
            "2",
            SearchKind::Literal,
            true,
            false,
            flat(0, 1),
        );
        assert_eq!(after, "2\n2\n2\n3\n2\n4\n");
    }

    #[test]
    fn overlapping_context_is_not_duplicated() {
        let (text, _) = render(
            MORE_NUMBERS,
            "4",
            SearchKind::Literal,
            true,
            false,
            flat(2, 2),
        );
        assert_eq!(text, "2\n3\n4\n5\n6\n2\n4\n");

        let (regex, _) = render(
            MORE_NUMBERS,
            "[23]",
            SearchKind::Regex,
            true,
            false,
            flat(1, 1),
        );
        assert_eq!(regex, "1\n2\n2\n2\n3\n4\n6\n2\n4\n");
    }

    #[test]
    fn zero_context_prints_only_kept_lines() {
        let (text, _) = render(
            MORE_NUMBERS,
            "2",
            SearchKind::Literal,
            true,
            false,
            flat(0, 0),
        );
        assert_eq!(text, "2\n2\n2\n2\n");
    }

    #[test]
    fn exclude_applies_context_to_leftover_lines() {
        let (text, matched) = render(
            MORE_NUMBERS,
            "[23]",
            SearchKind::Regex,
            true,
            true,
            flat(1, 1),
        );
        assert_eq!(text, "0\n1\n2\n3\n4\n5\n6\n2\n4\n");
        assert_eq!(matched, 6);
    }

    #[test]
    fn line_numbers_are_one_based_and_padded() {
        let opts = FilterOptions {
            before_context: 1,
            after_context: 1,
            line_numbers: true,
            ..FilterOptions::default()
        };
        let (text, _) = render(MORE_NUMBERS, "2", SearchKind::Literal, true, false, opts);
        assert_eq!(
            text,
            "    2: 1\n    3: 2\n    4: 2\n    5: 2\n    6: 3\n    9: 6\n   10: 2\n   11: 4\n"
        );
    }

    #[test]
    fn inverted_search_still_prints_original_line_numbers() {
        let opts = FilterOptions {
            before_context: 1,
            after_context: 1,
            line_numbers: true,
            ..FilterOptions::default()
        };
        let (text, _) = render(MORE_NUMBERS, "2", SearchKind::Literal, true, true, opts);
        assert_eq!(
            text,
            "    1: 0\n    2: 1\n    3: 2\n    5: 2\n    6: 3\n    7: 4\n    8: 5\n    9: 6\n   10: 2\n   11: 4\n"
        );
    }

    #[test]
    fn indented_context_repeats_the_match_inside_the_block() {
        let opts = FilterOptions {
            before_context: 1,
            after_context: 1,
            indent_context: true,
            indent_width: 4,
            ..FilterOptions::default()
        };
        let (text, matched) = render(MORE_NUMBERS, "2", SearchKind::Literal, true, false, opts);
        assert_eq!(
            text,
            "\
2
    1
    2
    2
2
    2
    2
    2
2
    2
    2
    3
2
    6
    2
    4
"
        );
        assert_eq!(matched, 4);
    }

    #[test]
    fn indented_context_with_separate_sides_and_overlap() {
        let leading = FilterOptions {
            before_context: 1,
            after_context: 0,
            indent_context: true,
            ..FilterOptions::default()
        };
        let (text, _) = render(
            MORE_NUMBERS,
            "2",
            SearchKind::Literal,
            true,
            false,
            leading,
        );
        assert_eq!(
            text,
            "\
2
    1
    2
2
    2
    2
2
    2
    2
2
    6
    2
"
        );

        let wide = FilterOptions {
            before_context: 2,
            after_context: 2,
            indent_context: true,
            ..FilterOptions::default()
        };
        let (text, _) = render(MORE_NUMBERS, "4", SearchKind::Literal, true, false, wide);
        assert_eq!(
            text,
            "\
4
    2
    3
    4
    5
    6
4
    6
    2
    4
"
        );
    }

    #[test]
    fn indent_flag_without_context_does_not_duplicate_lines() {
        let opts = FilterOptions {
            indent_context: true,
            ..FilterOptions::default()
        };
        let (text, _) = render(MORE_NUMBERS, "2", SearchKind::Literal, true, false, opts);
        assert_eq!(text, "2\n2\n2\n2\n");
    }

    #[test]
    fn indented_exclude_keeps_context_around_leftovers() {
        let opts = FilterOptions {
            before_context: 1,
            after_context: 1,
            indent_context: true,
            ..FilterOptions::default()
        };
        let (text, _) = render(MORE_NUMBERS, "[23]", SearchKind::Regex, true, true, opts);
        assert_eq!(
            text,
            "\
0
    0
    1
1
    0
    1
    2
4
    3
    4
    5
5
    4
    5
    6
6
    5
    6
    2
4
    2
    4
"
        );
    }

    #[test]
    fn indented_line_numbers_include_the_repeated_match() {
        let opts = FilterOptions {
            before_context: 1,
            after_context: 1,
            line_numbers: true,
            indent_context: true,
            indent_width: 4,
            ..FilterOptions::default()
        };
        let (text, _) = render(MORE_NUMBERS, "2", SearchKind::Literal, true, false, opts);
        assert_eq!(
            text,
            concat!(
                "    3: 2\n",
                "        2: 1\n",
                "        3: 2\n",
                "        4: 2\n",
                "    4: 2\n",
                "        3: 2\n",
                "        4: 2\n",
                "        5: 2\n",
                "    5: 2\n",
                "        4: 2\n",
                "        5: 2\n",
                "        6: 3\n",
                "   10: 2\n",
                "        9: 6\n",
                "       10: 2\n",
                "       11: 4\n",
            )
        );
    }

    #[test]
    fn separator_appears_only_between_gaps() {
        let opts = FilterOptions {
            before_context: 1,
            after_context: 1,
            separator: Some("--".to_string()),
            ..FilterOptions::default()
        };
        let (text, _) = render(
            "a\nb\nmatch\nc\nd\ne\nmatch\n",
            "match",
            SearchKind::Literal,
            true,
            false,
            opts,
        );
        assert_eq!(text, "b\nmatch\nc\n--\ne\nmatch\n");
    }

    #[test]
    fn literal_search_is_case_insensitive_by_default() {
        let (text, _) = render(
            "Error: disk\nerror: disk\nWARN: x",
            "error",
            SearchKind::Literal,
            false,
            false,
            FilterOptions::default(),
        );
        assert_eq!(text, "Error: disk\nerror: disk\n");
    }

    #[test]
    fn regex_search_is_case_sensitive_by_default() {
        let (text, _) = render(
            "Error: disk\nerror: disk\nWARN: x",
            "Error",
            SearchKind::Regex,
            true,
            false,
            FilterOptions::default(),
        );
        assert_eq!(text, "Error: disk\n");
    }

    #[test]
    fn count_only_ignores_context_lines() {
        let opts = FilterOptions {
            before_context: 5,
            after_context: 5,
            count_only: true,
            ..FilterOptions::default()
        };
        let (text, matched) = render(MORE_NUMBERS, "2", SearchKind::Literal, true, false, opts);
        assert_eq!(text, "");
        assert_eq!(matched, 4);
    }

    #[test]
    fn reader_strips_crlf_and_streams() {
        use std::io::Cursor;
        let matcher = Matcher::new("2", SearchKind::Literal, true, false).unwrap();
        let opts = flat(1, 0);
        let mut buf = Vec::new();
        let matched = filter_reader(
            Cursor::new("0\r\n1\r\n2\r\n2\r\n"),
            &matcher,
            &opts,
            &mut buf,
        )
        .unwrap();
        assert_eq!(matched, 2);
        assert_eq!(String::from_utf8(buf).unwrap(), "1\n2\n2\n");
    }
}
