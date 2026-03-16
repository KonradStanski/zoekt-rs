use std::fmt::{self, Display};

use regex::Regex;
use regex_syntax::hir::{Capture, Hir, HirKind, Literal, Repetition};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchTarget {
    File,
    Content,
    Both,
}

impl Default for SearchTarget {
    fn default() -> Self {
        Self::Both
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchType {
    FileMatch,
    FileName,
    Repo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubstringQuery {
    pub pattern: String,
    pub target: SearchTarget,
    pub case_sensitive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegexQuery {
    pub pattern: String,
    pub target: SearchTarget,
    pub case_sensitive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaQuery {
    pub field: String,
    pub value_pattern: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Query {
    Const(bool),
    Substring(SubstringQuery),
    Regex(RegexQuery),
    Repo(String),
    Branch(String),
    Language(String),
    Symbol(Box<Query>),
    Type { kind: SearchType, child: Box<Query> },
    Meta(MetaQuery),
    Not(Box<Query>),
    And(Vec<Query>),
    Or(Vec<Query>),
}

impl Query {
    pub fn simplify(self) -> Self {
        match self {
            Self::And(children) => {
                let mut flat = Vec::new();
                for child in children {
                    match child.simplify() {
                        Self::And(grandchildren) => flat.extend(grandchildren),
                        Self::Const(true) => {}
                        Self::Const(false) => return Self::Const(false),
                        other => flat.push(other),
                    }
                }
                if flat.is_empty() {
                    Self::Const(true)
                } else if flat.len() == 1 {
                    flat.into_iter().next().unwrap()
                } else {
                    Self::And(flat)
                }
            }
            Self::Or(children) => {
                let mut flat = Vec::new();
                for child in children {
                    match child.simplify() {
                        Self::Or(grandchildren) => flat.extend(grandchildren),
                        Self::Const(false) => {}
                        Self::Const(true) => return Self::Const(true),
                        other => flat.push(other),
                    }
                }
                if flat.is_empty() {
                    Self::Const(false)
                } else if flat.len() == 1 {
                    flat.into_iter().next().unwrap()
                } else {
                    Self::Or(flat)
                }
            }
            Self::Not(inner) => match inner.simplify() {
                Self::Const(value) => Self::Const(!value),
                other => Self::Not(Box::new(other)),
            },
            Self::Type { kind, child } => Self::Type {
                kind,
                child: Box::new(child.simplify()),
            },
            Self::Symbol(inner) => Self::Symbol(Box::new(inner.simplify())),
            other => other,
        }
    }
}

impl Display for Query {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Const(true) => f.write_str("TRUE"),
            Self::Const(false) => f.write_str("FALSE"),
            Self::Substring(q) => {
                let prefix = match q.target {
                    SearchTarget::File => "file:",
                    SearchTarget::Content => "content:",
                    SearchTarget::Both => "",
                };
                write!(f, "{prefix}{:?}", q.pattern)
            }
            Self::Regex(q) => {
                let prefix = match q.target {
                    SearchTarget::File => "file:",
                    SearchTarget::Content => "content:",
                    SearchTarget::Both => "",
                };
                write!(f, "{prefix}regex:{:?}", q.pattern)
            }
            Self::Repo(value) => write!(f, "repo:{value}"),
            Self::Branch(value) => write!(f, "branch:{value}"),
            Self::Language(value) => write!(f, "lang:{value}"),
            Self::Symbol(inner) => write!(f, "sym:{inner}"),
            Self::Type { kind, child } => write!(
                f,
                "type:{} {child}",
                match kind {
                    SearchType::FileMatch => "filematch",
                    SearchType::FileName => "filename",
                    SearchType::Repo => "repo",
                }
            ),
            Self::Meta(m) => write!(f, "meta:{}:{}", m.field, m.value_pattern),
            Self::Not(inner) => write!(f, "-{inner}"),
            Self::And(children) => {
                let rendered = children
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
                write!(f, "({rendered})")
            }
            Self::Or(children) => {
                let rendered = children
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" or ");
                write!(f, "({rendered})")
            }
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ParseError {
    #[error("unexpected end of query")]
    Eof,
    #[error("unexpected token {0}")]
    Unexpected(String),
    #[error("invalid meta query {0}")]
    InvalidMeta(String),
    #[error("invalid type {0}")]
    InvalidType(String),
    #[error("invalid regex {0}")]
    InvalidRegex(String),
}

pub fn parse(query: &str) -> Result<Query, ParseError> {
    let mut parser = Parser::new(query);
    let parsed = parser.parse_expression_list()?;
    if parser.peek().is_some() {
        return Err(ParseError::Unexpected(parser.remaining().to_string()));
    }
    Ok(parsed.simplify())
}

struct Parser<'a> {
    input: &'a str,
    cursor: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, cursor: 0 }
    }

    fn remaining(&self) -> &str {
        &self.input[self.cursor..]
    }

    fn parse_expression_list(&mut self) -> Result<Query, ParseError> {
        let mut parts = Vec::new();
        let mut current_or = Vec::new();

        while let Some(token) = self.peek() {
            if token == ")" {
                break;
            }
            if token.eq_ignore_ascii_case("or") {
                self.next_token();
                if current_or.is_empty() {
                    current_or.push(Query::Const(false));
                }
                parts.push(if current_or.len() == 1 {
                    current_or.pop().unwrap()
                } else {
                    Query::And(std::mem::take(&mut current_or))
                });
                continue;
            }
            current_or.push(self.parse_expression()?);
        }

        if !current_or.is_empty() {
            parts.push(if current_or.len() == 1 {
                current_or.pop().unwrap()
            } else {
                Query::And(current_or)
            });
        }

        Ok(if parts.len() <= 1 {
            parts.into_iter().next().unwrap_or(Query::Const(true))
        } else {
            Query::Or(parts)
        })
    }

    fn parse_expression(&mut self) -> Result<Query, ParseError> {
        let token = self.next_token().ok_or(ParseError::Eof)?;
        match token.as_str() {
            "(" => {
                let expr = self.parse_expression_list()?;
                match self.next_token().as_deref() {
                    Some(")") => Ok(expr),
                    _ => Err(ParseError::Unexpected("missing ')'".into())),
                }
            }
            ")" => Err(ParseError::Unexpected(")".into())),
            "-" => Ok(Query::Not(Box::new(self.parse_expression()?))),
            _ => self.parse_atom(&token),
        }
    }

    fn parse_atom(&self, token: &str) -> Result<Query, ParseError> {
        if let Some(value) = token.strip_prefix("repo:") {
            return Ok(Query::Repo(value.to_string()));
        }
        if let Some(value) = token.strip_prefix("branch:") {
            return Ok(Query::Branch(value.to_string()));
        }
        if let Some(value) = token.strip_prefix("lang:") {
            return Ok(Query::Language(value.to_string()));
        }
        if let Some(value) = token.strip_prefix("sym:") {
            return Ok(Query::Symbol(Box::new(regex_or_substring(
                value,
                SearchTarget::Both,
            )?)));
        }
        if let Some(value) = token.strip_prefix("file:") {
            return regex_or_substring(value, SearchTarget::File);
        }
        if let Some(value) = token.strip_prefix("content:") {
            return regex_or_substring(value, SearchTarget::Content);
        }
        if let Some(value) = token.strip_prefix("type:") {
            let kind = match value {
                "filematch" => SearchType::FileMatch,
                "file" | "filename" => SearchType::FileName,
                "repo" => SearchType::Repo,
                _ => return Err(ParseError::InvalidType(value.to_string())),
            };
            return Ok(Query::Type {
                kind,
                child: Box::new(Query::Const(true)),
            });
        }
        if let Some(value) = token.strip_prefix("meta:") {
            let (field, value_pattern) = value
                .split_once(':')
                .ok_or_else(|| ParseError::InvalidMeta(value.to_string()))?;
            compile_regex(value_pattern)?;
            return Ok(Query::Meta(MetaQuery {
                field: field.to_string(),
                value_pattern: value_pattern.to_string(),
            }));
        }

        regex_or_substring(token, SearchTarget::Both)
    }

    fn peek(&self) -> Option<String> {
        let mut clone = Self {
            input: self.input,
            cursor: self.cursor,
        };
        clone.next_token()
    }

    fn next_token(&mut self) -> Option<String> {
        self.skip_ws();
        let bytes = self.input.as_bytes();
        if self.cursor >= bytes.len() {
            return None;
        }

        match bytes[self.cursor] as char {
            '(' | ')' | '-' => {
                let ch = bytes[self.cursor] as char;
                self.cursor += 1;
                Some(ch.to_string())
            }
            '"' => Some(self.read_quoted()),
            _ => {
                let start = self.cursor;
                while self.cursor < bytes.len() {
                    let ch = bytes[self.cursor] as char;
                    if ch.is_whitespace() || matches!(ch, '(' | ')') {
                        break;
                    }
                    self.cursor += 1;
                }
                Some(self.input[start..self.cursor].to_string())
            }
        }
    }

    fn read_quoted(&mut self) -> String {
        let mut out = String::new();
        self.cursor += 1;
        while self.cursor < self.input.len() {
            let ch = self.input.as_bytes()[self.cursor] as char;
            self.cursor += 1;
            match ch {
                '"' => break,
                '\\' if self.cursor < self.input.len() => {
                    let escaped = self.input.as_bytes()[self.cursor] as char;
                    self.cursor += 1;
                    out.push(escaped);
                }
                other => out.push(other),
            }
        }
        out
    }

    fn skip_ws(&mut self) {
        while self.cursor < self.input.len()
            && self.input.as_bytes()[self.cursor].is_ascii_whitespace()
        {
            self.cursor += 1;
        }
    }
}

fn regex_or_substring(token: &str, target: SearchTarget) -> Result<Query, ParseError> {
    if is_regex_pattern(token) {
        compile_regex(token)?;
        Ok(Query::Regex(RegexQuery {
            pattern: token.to_string(),
            target,
            case_sensitive: has_uppercase(token),
        }))
    } else {
        Ok(Query::Substring(SubstringQuery {
            pattern: token.to_string(),
            target,
            case_sensitive: has_uppercase(token),
        }))
    }
}

fn compile_regex(pattern: &str) -> Result<(), ParseError> {
    Regex::new(pattern)
        .map(|_| ())
        .map_err(|err| ParseError::InvalidRegex(err.to_string()))
}

fn has_uppercase(input: &str) -> bool {
    input.chars().any(char::is_uppercase)
}

fn is_regex_pattern(token: &str) -> bool {
    let mut escaped = false;
    for ch in token.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if matches!(
            ch,
            '.' | '*' | '+' | '?' | '[' | ']' | '(' | ')' | '|' | '^' | '$' | '{' | '}'
        ) {
            return true;
        }
    }
    false
}

pub fn regex_literals(pattern: &str) -> Result<Vec<String>, ParseError> {
    let hir = regex_syntax::Parser::new()
        .parse(pattern)
        .map_err(|err| ParseError::InvalidRegex(err.to_string()))?;
    let mut literals = required_literals(&hir);
    literals.sort();
    literals.dedup();
    Ok(literals)
}

fn required_literals(hir: &Hir) -> Vec<String> {
    match hir.kind() {
        HirKind::Literal(Literal(bytes)) => {
            let literal = String::from_utf8_lossy(bytes).into_owned();
            if literal.is_empty() {
                Vec::new()
            } else {
                vec![literal]
            }
        }
        HirKind::Concat(parts) => parts.iter().flat_map(required_literals).collect(),
        HirKind::Capture(Capture { sub, .. }) => required_literals(sub),
        HirKind::Repetition(Repetition { sub, min, .. }) => {
            if *min == 0 {
                Vec::new()
            } else {
                required_literals(sub)
            }
        }
        HirKind::Alternation(_) => Vec::new(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Query, SearchTarget, parse, regex_literals};

    #[test]
    fn parses_basic_and_or() {
        let parsed = parse("hello file:README or branch:main").unwrap();
        assert!(matches!(parsed, Query::Or(parts) if parts.len() == 2));
    }

    #[test]
    fn parses_regex_and_substring_targets() {
        let parsed = parse("file:main content:a.*b").unwrap();
        match parsed {
            Query::And(parts) => {
                assert!(matches!(&parts[0], Query::Substring(q) if q.target == SearchTarget::File));
                assert!(matches!(&parts[1], Query::Regex(q) if q.target == SearchTarget::Content));
            }
            other => panic!("unexpected query: {other:?}"),
        }
    }

    #[test]
    fn parses_meta_queries() {
        let parsed = parse("meta:team:search").unwrap();
        assert!(matches!(parsed, Query::Meta(_)));
    }

    #[test]
    fn parses_quoted_terms() {
        let parsed = parse("\"hello world\"").unwrap();
        assert!(matches!(parsed, Query::Substring(q) if q.pattern == "hello world"));
    }

    #[test]
    fn extracts_required_literals_from_regex() {
        let literals = regex_literals("alpha.*beta").unwrap();
        assert_eq!(literals, vec!["alpha".to_string(), "beta".to_string()]);
    }

    #[test]
    fn drops_branch_specific_literals_from_alternation() {
        let literals = regex_literals("(alpha|beta)gamma").unwrap();
        assert_eq!(literals, vec!["gamma".to_string()]);
    }
}
