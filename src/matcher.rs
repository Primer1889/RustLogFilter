use regex::{Regex, RegexBuilder};

/// 搜索方式。字面量会先转义，正则按 Rust `regex` 语法逐行匹配。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKind {
    Literal,
    Regex,
}

/// 判断一行是否应该保留。
///
/// `keeps` 为真表示这一行是过滤结果本身，而不是被上下文带出来的行。
/// 排除模式（`invert`）作用在匹配结果上：不匹配模式的行才被保留，
/// 上下文随后围绕这些保留行展开，与 Filter Lines 的 Exclude 命令一致。
#[derive(Clone)]
pub struct Matcher {
    regex: Regex,
    invert: bool,
}

impl Matcher {
    pub fn new(
        needle: &str,
        kind: SearchKind,
        case_sensitive: bool,
        invert: bool,
    ) -> Result<Self, regex::Error> {
        let pattern = match kind {
            SearchKind::Literal => regex::escape(needle),
            SearchKind::Regex => needle.to_string(),
        };
        let regex = RegexBuilder::new(&pattern)
            .case_insensitive(!case_sensitive)
            .build()?;
        Ok(Self { regex, invert })
    }

    pub fn keeps(&self, line: &str) -> bool {
        self.regex.is_match(line) != self.invert
    }

    /// 这一行里命中的字节区间。排除模式下不高亮。
    pub fn hit_ranges(&self, line: &str) -> Vec<(usize, usize)> {
        if self.invert {
            return Vec::new();
        }
        self.regex
            .find_iter(line)
            .map(|hit| (hit.start(), hit.end()))
            .collect()
    }

    /// 这一行里的命中次数。排除模式下为 0。
    pub fn hit_count(&self, line: &str) -> usize {
        if self.invert {
            0
        } else {
            self.regex.find_iter(line).count()
        }
    }
}

/// 未显式指定时：字面量忽略大小写，正则区分大小写。
pub fn case_sensitive(kind: SearchKind, ignore_case: bool, force_sensitive: bool) -> bool {
    if ignore_case {
        false
    } else if force_sensitive {
        true
    } else {
        matches!(kind, SearchKind::Regex)
    }
}

/// 解析 `N` 或 `before:after`。空白会被忽略。
pub fn parse_context_spec(text: &str) -> Result<(usize, usize), String> {
    let text = text.trim();
    if let Some((before, after)) = text.split_once(':') {
        Ok((parse_usize(before)?, parse_usize(after)?))
    } else {
        let n = parse_usize(text)?;
        Ok((n, n))
    }
}

/// `-B` / `-A` 覆盖 `-C` 中对应的一侧。
pub fn resolve_context(
    spec: Option<(usize, usize)>,
    before: Option<usize>,
    after: Option<usize>,
) -> (usize, usize) {
    let (spec_before, spec_after) = spec.unwrap_or((0, 0));
    (
        before.unwrap_or(spec_before),
        after.unwrap_or(spec_after),
    )
}

fn parse_usize(text: &str) -> Result<usize, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("上下文必须是非负整数，或 before:after".into());
    }
    text.parse::<usize>()
        .map_err(|_| format!("无效的上下文行数: {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_escapes_metacharacters() {
        let matcher = Matcher::new("a.b", SearchKind::Literal, true, false).unwrap();
        assert!(matcher.keeps("a.b"));
        assert!(!matcher.keeps("axb"));
    }

    #[test]
    fn empty_needle_matches_every_line() {
        let matcher = Matcher::new("", SearchKind::Literal, true, false).unwrap();
        assert!(matcher.keeps(""));
        assert!(matcher.keeps("anything"));
    }

    #[test]
    fn invert_keeps_non_matching_lines() {
        let matcher = Matcher::new("2", SearchKind::Literal, true, true).unwrap();
        assert!(!matcher.keeps("2"));
        assert!(matcher.keeps("3"));
    }

    #[test]
    fn default_case_sensitivity_follows_search_kind() {
        assert!(!case_sensitive(SearchKind::Literal, false, false));
        assert!(case_sensitive(SearchKind::Regex, false, false));
        assert!(!case_sensitive(SearchKind::Regex, true, false));
        assert!(case_sensitive(SearchKind::Literal, false, true));
    }

    #[test]
    fn context_spec_accepts_single_number_and_pair() {
        assert_eq!(parse_context_spec("1").unwrap(), (1, 1));
        assert_eq!(parse_context_spec(" 1 : 0 ").unwrap(), (1, 0));
        assert!(parse_context_spec("1:").is_err());
        assert!(parse_context_spec("-1").is_err());
        assert!(parse_context_spec("a").is_err());
    }

    #[test]
    fn before_and_after_override_context_spec() {
        assert_eq!(resolve_context(Some((2, 2)), Some(1), None), (1, 2));
        assert_eq!(resolve_context(None, None, Some(3)), (0, 3));
    }
}
