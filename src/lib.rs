//! 日志行过滤。
//!
//! 行为对齐 [Filter Lines](https://github.com/earshinov/vscode-filter-lines)：
//! 用字面量或正则保留/排除行，并可以带上前后文。排除模式的上下文围绕
//! 剩下的行，而不是围绕被排除的行。

mod document;
mod filter;
mod matcher;

pub use document::{filter_document, Document, Filtered, Row};
pub use filter::{filter_lines, filter_reader, FilterOptions};
pub use matcher::{
    case_sensitive, parse_context_spec, resolve_context, Matcher, SearchKind,
};
