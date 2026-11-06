use std::borrow::Cow;
use std::collections::VecDeque;

use crate::{FilterOptions, Matcher};

/// 整份日志的字节和行起始偏移。过滤时不复制行文本。
#[derive(Clone, Debug)]
pub struct Document {
    bytes: Vec<u8>,
    /// 每一行的起始字节。末尾换行不会多出一行。
    starts: Vec<u64>,
}

/// 结果列表中的一行。`index` 指向 [`Document`] 里的原始行号（从 0 开始）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub index: u32,
    pub indent: bool,
}

#[derive(Clone, Debug)]
pub struct Filtered {
    pub rows: Vec<Row>,
    pub matched: u64,
}

impl Document {
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        let mut starts = Vec::new();
        if !bytes.is_empty() {
            starts.push(0);
            for (i, byte) in bytes.iter().enumerate() {
                if *byte == b'\n' && i + 1 < bytes.len() {
                    starts.push((i as u64) + 1);
                }
            }
        }
        Self { bytes, starts }
    }

    pub fn line_count(&self) -> usize {
        self.starts.len()
    }

    pub fn len_bytes(&self) -> usize {
        self.bytes.len()
    }

    /// 一个空行，用来新建可编辑的空白标签。
    pub fn blank() -> Self {
        Self {
            bytes: Vec::new(),
            starts: vec![0],
        }
    }

    /// 用 `insert` 替换 `[start, end)` 指定的字符范围。位置是行号和行内字符下标。
    /// 返回替换之后的光标位置。
    pub fn edit(
        &mut self,
        start_line: usize,
        start_char: usize,
        end_line: usize,
        end_char: usize,
        insert: &str,
    ) -> (usize, usize) {
        if self.line_count() == 0 {
            *self = Self::blank();
        }
        let (start_line, start_char, end_line, end_char) =
            ordered_edit(self, start_line, start_char, end_line, end_char);
        let mut start = self.char_byte(start_line, start_char);
        let mut end = self.char_byte(end_line, end_char);
        if end < start {
            std::mem::swap(&mut start, &mut end);
        }
        let mut bytes = Vec::with_capacity(self.bytes.len() - (end - start) + insert.len());
        bytes.extend_from_slice(&self.bytes[..start]);
        bytes.extend_from_slice(insert.as_bytes());
        bytes.extend_from_slice(&self.bytes[end..]);
        *self = Self::from_bytes(bytes);
        if self.line_count() == 0 {
            *self = Self::blank();
        }
        let extra_lines = insert.bytes().filter(|byte| *byte == b'\n').count();
        let caret_line = start_line + extra_lines;
        let caret_char = if extra_lines == 0 {
            start_char + insert.chars().count()
        } else {
            insert
                .chars()
                .rev()
                .take_while(|ch| *ch != '\n')
                .count()
        };
        let caret_line = caret_line.min(self.line_count().saturating_sub(1));
        (caret_line, caret_char)
    }

    fn char_byte(&self, line: usize, chars: usize) -> usize {
        let (content_start, content_end) = self.content_bounds(line);
        match std::str::from_utf8(&self.bytes[content_start..content_end]) {
            Ok(text) => {
                let offset = text
                    .char_indices()
                    .nth(chars)
                    .map(|(index, _)| index)
                    .unwrap_or(text.len());
                content_start + offset
            }
            Err(_) => content_start + chars.min(content_end - content_start),
        }
    }

    fn content_bounds(&self, index: usize) -> (usize, usize) {
        let start = self.starts[index] as usize;
        let next = self
            .starts
            .get(index + 1)
            .copied()
            .unwrap_or(self.bytes.len() as u64) as usize;
        let mut content_end = next;
        if content_end > start && self.bytes[content_end - 1] == b'\n' {
            content_end -= 1;
        }
        if content_end > start && self.bytes[content_end - 1] == b'\r' {
            content_end -= 1;
        }
        (start, content_end)
    }

    pub fn line(&self, index: usize) -> Cow<'_, str> {
        let bytes = self.line_bytes(index);
        match std::str::from_utf8(bytes) {
            Ok(text) => Cow::Borrowed(text),
            Err(_) => Cow::Owned(String::from_utf8_lossy(bytes).into_owned()),
        }
    }

    fn line_bytes(&self, index: usize) -> &[u8] {
        let start = self.starts[index] as usize;
        let end = self
            .starts
            .get(index + 1)
            .copied()
            .unwrap_or(self.bytes.len() as u64) as usize;
        let mut end = end;
        if end > start && self.bytes[end - 1] == b'\n' {
            end -= 1;
        }
        if end > start && self.bytes[end - 1] == b'\r' {
            end -= 1;
        }
        &self.bytes[start..end]
    }
}

/// 按行号收集过滤结果。空模式应由调用方直接显示全部行，不必走到这里。
pub fn filter_document(doc: &Document, matcher: &Matcher, opts: &FilterOptions) -> Filtered {
    let count = doc.line_count();
    let keeps = |index: usize| matcher.keeps(doc.line(index).as_ref());
    let (rows, matched) = if opts.indent_context && opts.before_context + opts.after_context > 0 {
        filter_indented(count, keeps, opts.before_context, opts.after_context)
    } else {
        filter_flat(count, keeps, opts.before_context, opts.after_context)
    };
    Filtered { rows, matched }
}

fn filter_flat(
    count: usize,
    keeps: impl Fn(usize) -> bool,
    before: usize,
    after: usize,
) -> (Vec<Row>, u64) {
    let mut before_buf = VecDeque::new();
    let mut last_emitted: isize = -1;
    let mut emit_through = None;
    let mut rows = Vec::new();
    let mut matched = 0u64;

    for idx in 0..count {
        let keep = keeps(idx);
        if keep {
            matched += 1;
            let start = idx.saturating_sub(before);
            while let Some(&front) = before_buf.front() {
                if front < start || (front as isize) <= last_emitted {
                    before_buf.pop_front();
                } else {
                    break;
                }
            }
            while let Some(front) = before_buf.pop_front() {
                push(&mut rows, front, false, &mut last_emitted);
            }
            if (idx as isize) > last_emitted {
                push(&mut rows, idx, false, &mut last_emitted);
            }
            let through = idx.saturating_add(after);
            emit_through = Some(emit_through.map_or(through, |end: usize| end.max(through)));
        } else if emit_through.is_some_and(|end| idx <= end) && (idx as isize) > last_emitted {
            push(&mut rows, idx, false, &mut last_emitted);
        }

        if before > 0 {
            before_buf.push_back(idx);
            while before_buf.len() > before {
                before_buf.pop_front();
            }
        }
    }
    (rows, matched)
}

struct Pending {
    match_idx: usize,
    before: Vec<usize>,
    after_needed: usize,
    after: Vec<usize>,
}

fn filter_indented(
    count: usize,
    keeps: impl Fn(usize) -> bool,
    before: usize,
    after: usize,
) -> (Vec<Row>, u64) {
    let mut before_buf = VecDeque::new();
    let mut pending: VecDeque<Pending> = VecDeque::new();
    let mut rows = Vec::new();
    let mut matched = 0u64;

    for idx in 0..count {
        for block in &mut pending {
            if idx > block.match_idx && block.after.len() < block.after_needed {
                block.after.push(idx);
            }
        }
        emit_ready(&mut pending, &mut rows);

        if keeps(idx) {
            matched += 1;
            pending.push_back(Pending {
                match_idx: idx,
                before: before_buf.iter().copied().collect(),
                after_needed: after,
                after: Vec::new(),
            });
            emit_ready(&mut pending, &mut rows);
        }

        if before > 0 {
            before_buf.push_back(idx);
            while before_buf.len() > before {
                before_buf.pop_front();
            }
        }
    }
    while let Some(block) = pending.pop_front() {
        emit_block(block, &mut rows);
    }
    (rows, matched)
}

fn emit_ready(pending: &mut VecDeque<Pending>, rows: &mut Vec<Row>) {
    while pending
        .front()
        .is_some_and(|block| block.after.len() == block.after_needed)
    {
        let block = pending.pop_front().expect("front is ready");
        emit_block(block, rows);
    }
}

fn emit_block(block: Pending, rows: &mut Vec<Row>) {
    push_unchecked(rows, block.match_idx, false);
    let window_len = block.before.len() + 1 + block.after.len();
    if window_len > 1 {
        for idx in block.before {
            push_unchecked(rows, idx, true);
        }
        push_unchecked(rows, block.match_idx, true);
        for idx in block.after {
            push_unchecked(rows, idx, true);
        }
    }
}

fn push(rows: &mut Vec<Row>, index: usize, indent: bool, last_emitted: &mut isize) {
    push_unchecked(rows, index, indent);
    *last_emitted = index as isize;
}

fn ordered_edit(
    doc: &Document,
    mut a_line: usize,
    mut a_char: usize,
    mut b_line: usize,
    mut b_char: usize,
) -> (usize, usize, usize, usize) {
    if (b_line, b_char) < (a_line, a_char) {
        std::mem::swap(&mut a_line, &mut b_line);
        std::mem::swap(&mut a_char, &mut b_char);
    }
    let last = doc.line_count().saturating_sub(1);
    a_line = a_line.min(last);
    b_line = b_line.min(last);
    let a_len = doc.line(a_line).chars().count();
    let b_len = doc.line(b_line).chars().count();
    a_char = a_char.min(a_len);
    b_char = b_char.min(b_len);
    if a_line == b_line && b_char < a_char {
        std::mem::swap(&mut a_char, &mut b_char);
    }
    (a_line, a_char, b_line, b_char)
}

fn push_unchecked(rows: &mut Vec<Row>, index: usize, indent: bool) {
    rows.push(Row {
        index: index as u32,
        indent,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{filter_lines, FilterOptions, Matcher, SearchKind};
    use std::time::Instant;

    const MORE_NUMBERS: &str = "0\n1\n2\n2\n2\n3\n4\n5\n6\n2\n4";

    fn assert_same(
        text: &str,
        pattern: &str,
        regex: bool,
        case_sensitive: bool,
        invert: bool,
        opts: FilterOptions,
    ) {
        let doc = Document::from_bytes(text.as_bytes().to_vec());
        let kind = if regex {
            SearchKind::Regex
        } else {
            SearchKind::Literal
        };
        let matcher = Matcher::new(pattern, kind, case_sensitive, invert).unwrap();
        let filtered = filter_document(&doc, &matcher, &opts);
        let mut expected_buf = Vec::new();
        let expected_matched = filter_lines(
            text.lines().map(str::to_string),
            &matcher,
            &opts,
            &mut expected_buf,
        )
        .unwrap();
        assert_eq!(filtered.matched, expected_matched);
        assert_eq!(render(&doc, &filtered.rows, &opts), String::from_utf8(expected_buf).unwrap());
    }

    fn render(doc: &Document, rows: &[Row], opts: &FilterOptions) -> String {
        let mut out = String::new();
        for row in rows {
            if row.indent {
                for _ in 0..opts.indent_width {
                    out.push(' ');
                }
            }
            if opts.line_numbers {
                out.push_str(&format!("{:>5}: ", row.index + 1));
            }
            out.push_str(&doc.line(row.index as usize));
            out.push('\n');
        }
        out
    }

    #[test]
    fn indexes_lf_and_crlf_without_a_phantom_line() {
        let doc = Document::from_bytes(b"a\r\nb\nc\n".to_vec());
        assert_eq!(doc.line_count(), 3);
        assert_eq!(doc.line(0).as_ref(), "a");
        assert_eq!(doc.line(1).as_ref(), "b");
        assert_eq!(doc.line(2).as_ref(), "c");
    }

    #[test]
    fn indexed_filter_matches_the_streaming_output() {
        let cases = [
            FilterOptions {
                before_context: 1,
                after_context: 1,
                ..FilterOptions::default()
            },
            FilterOptions {
                before_context: 1,
                after_context: 0,
                line_numbers: true,
                ..FilterOptions::default()
            },
            FilterOptions {
                before_context: 1,
                after_context: 1,
                indent_context: true,
                line_numbers: true,
                ..FilterOptions::default()
            },
        ];
        for opts in cases {
            assert_same(MORE_NUMBERS, "2", false, true, false, opts.clone());
            assert_same(MORE_NUMBERS, "[23]", true, true, true, opts);
        }
    }

    #[test]
    fn large_log_is_filtered_without_copying_every_line() {
        let mut bytes = Vec::new();
        for i in 0..200_000 {
            if i % 10 == 0 {
                bytes.extend_from_slice(b"ERROR ");
            } else {
                bytes.extend_from_slice(b"info ");
            }
            bytes.extend_from_slice(i.to_string().as_bytes());
            bytes.push(b'\n');
        }
        let doc = Document::from_bytes(bytes);
        let matcher = Matcher::new("ERROR", SearchKind::Literal, true, false).unwrap();
        let opts = FilterOptions {
            before_context: 1,
            after_context: 1,
            ..FilterOptions::default()
        };
        let started = Instant::now();
        let filtered = filter_document(&doc, &matcher, &opts);
        assert!(
            started.elapsed().as_secs() < 5,
            "过滤 20 万行用了 {:?}",
            started.elapsed()
        );
        assert_eq!(filtered.matched, 20_000);
        assert!(filtered.rows.len() > filtered.matched as usize);
        assert_eq!(doc.line(0).as_ref(), "ERROR 0");
    }

    #[test]
    fn edit_inserts_and_splits_lines() {
        let mut doc = Document::from_bytes(b"ab\ncd".to_vec());
        assert_eq!(doc.edit(0, 1, 0, 1, "X"), (0, 2));
        assert_eq!(doc.line(0).as_ref(), "aXb");
        assert_eq!(doc.edit(0, 2, 0, 2, "\n"), (1, 0));
        assert_eq!(doc.line(0).as_ref(), "aX");
        assert_eq!(doc.line(1).as_ref(), "b");
        assert_eq!(doc.edit(0, 2, 1, 0, ""), (0, 2));
        assert_eq!(doc.line(0).as_ref(), "aXb");
        assert_eq!(doc.line(1).as_ref(), "cd");
    }

    #[test]
    fn blank_document_accepts_text() {
        let mut doc = Document::blank();
        assert_eq!(doc.edit(0, 0, 0, 0, "你好"), (0, 2));
        assert_eq!(doc.line(0).as_ref(), "你好");
    }
}
