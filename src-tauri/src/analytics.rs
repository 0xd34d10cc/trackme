use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, ensure, Context};
use serde::{Deserialize, Serialize};

use crate::activity::Entry;
use crate::tagger::tag_name;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryGrouping {
    #[default]
    Day,
    Week,
    Month,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityTotals {
    pub active_ms: i64,
    pub active_days: i64,
}

#[derive(Default, Serialize)]
pub struct HistoryAppUsage {
    #[serde(flatten)]
    pub totals: ActivityTotals,
    /// Each pair contains a UTC period start and the recorded duration, in ms.
    pub periods: Vec<(i64, i64)>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RangeUsage {
    pub totals: ActivityTotals,
    pub apps: BTreeMap<String, HistoryAppUsage>,
    pub has_data: bool,
    pub has_activity: bool,
    pub filter_applied: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayUsage {
    pub entries: Vec<Entry>,
    pub hidden_ms: i64,
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Tag(String),
    And,
    Or,
    Not,
    Open,
    Close,
}

fn tokenize(mut input: &str) -> anyhow::Result<Vec<Token>> {
    ensure!(input.len() <= 4096, "Filter is too long");
    let mut tokens = Vec::new();
    while !input.trim_start().is_empty() {
        input = input.trim_start();
        ensure!(tokens.len() < 128, "Filter has too many terms");
        let (token, len) = match input.as_bytes()[0] {
            b'(' => (Token::Open, 1),
            b')' => (Token::Close, 1),
            b'"' => {
                let mut escaped = false;
                let close = input[1..]
                    .char_indices()
                    .find_map(|(index, ch)| {
                        if escaped {
                            escaped = false;
                        } else if ch == '"' {
                            return Some(index + 2);
                        } else if ch == '\\' {
                            escaped = true;
                        }
                        None
                    })
                    .context("Unclosed quoted tag")?;
                let name = tag_name(
                    &serde_json::from_str::<String>(&input[..close])
                        .context("Invalid quoted tag")?,
                );
                ensure!(!name.is_empty(), "Tag name is empty");
                (Token::Tag(name), close)
            }
            _ => {
                let len = input
                    .find(|ch: char| ch.is_whitespace() || matches!(ch, '(' | ')' | '"'))
                    .unwrap_or(input.len());
                let word = tag_name(&input[..len]);
                let token = match word.as_str() {
                    "and" => Token::And,
                    "or" => Token::Or,
                    "not" => Token::Not,
                    _ => Token::Tag(word),
                };
                (token, len)
            }
        };
        tokens.push(token);
        input = &input[len..];
    }
    Ok(tokens)
}

/// SQL produced by the filter grammar. User text appears only in bind values.
#[derive(Debug)]
pub struct TagFilter {
    pub predicate: String,
    pub arguments: Vec<String>,
    pub tags: BTreeSet<String>,
}

impl TagFilter {
    pub fn parse(input: &str) -> anyhow::Result<Option<Self>> {
        let tokens = tokenize(input)?;
        if tokens.is_empty() {
            return Ok(None);
        }
        let mut tokens = tokens.into_iter().peekable();
        let mut arguments = Vec::new();
        let predicate = expression(&mut tokens, &mut arguments, 1)?;
        ensure!(
            tokens.next().is_none(),
            "Expected AND, OR, or end of filter"
        );
        let tags = arguments.iter().cloned().collect();
        Ok(Some(Self {
            predicate,
            arguments,
            tags,
        }))
    }
}

type Tokens = std::iter::Peekable<std::vec::IntoIter<Token>>;

fn expression(
    tokens: &mut Tokens,
    arguments: &mut Vec<String>,
    minimum: u8,
) -> anyhow::Result<String> {
    let mut left = match tokens.next() {
        Some(Token::Tag(name)) => {
            arguments.push(name);
            "list_contains(tags, ?)".to_owned()
        }
        Some(Token::Not) => format!("(NOT {})", expression(tokens, arguments, 3)?),
        Some(Token::Open) => {
            let contents = expression(tokens, arguments, 1)?;
            ensure!(
                tokens.next() == Some(Token::Close),
                "Expected a closing parenthesis"
            );
            contents
        }
        _ => bail!("Expected a tag, NOT, or an opening parenthesis"),
    };
    loop {
        let (operator, precedence) = match tokens.peek() {
            Some(Token::Or) => ("OR", 1),
            Some(Token::And) => ("AND", 2),
            _ => break,
        };
        if precedence < minimum {
            break;
        }
        tokens.next();
        let right = expression(tokens, arguments, precedence + 1)?;
        left = format!("({left} {operator} {right})");
    }
    Ok(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_precedence_and_binds_tags() {
        let filter = TagFilter::parse("games and PRODUCTIVITY or not movies")
            .unwrap()
            .unwrap();
        assert_eq!(
            filter.predicate,
            "((list_contains(tags, ?) AND list_contains(tags, ?)) OR (NOT list_contains(tags, ?)))"
        );
        assert_eq!(filter.arguments, ["games", "productivity", "movies"]);
        let filter = TagFilter::parse(r#"not (games or "title's tag")"#)
            .unwrap()
            .unwrap();
        assert_eq!(
            filter.predicate,
            "(NOT (list_contains(tags, ?) OR list_contains(tags, ?)))"
        );
        assert_eq!(filter.arguments, ["games", "title's tag"]);
        for invalid in [
            "games productivity",
            "games or",
            "(games",
            "games)",
            "not",
            "\"",
        ] {
            assert!(TagFilter::parse(invalid).is_err(), "{invalid}");
        }
    }
}
