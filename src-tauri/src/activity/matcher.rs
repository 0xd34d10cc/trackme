use std::fmt::{self, Display};

use anyhow::anyhow;
use nom::branch::alt;
use nom::bytes::complete::{escaped, tag, take_until};
use nom::character::complete::one_of;
use nom::combinator::{map_opt, map_res};
use nom::multi::fold_many0;
use nom::sequence::{delimited, pair, preceded, separated_pair};
use nom::Parser;
use regex::Regex;

use super::Activity;

pub trait Matcher<Input: ?Sized = Activity> {
    fn matches(&self, activity: &Input) -> bool;
}

#[derive(Clone, Copy)]
pub enum Field {
    Exe,
    Title,
}

impl Field {
    fn get_from(self, activity: &Activity) -> &str {
        match self {
            Field::Exe => &activity.exe,
            Field::Title => &activity.title,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Field::Exe => "exe",
            Field::Title => "title",
        }
    }
}

pub enum Rule {
    And(Box<Rule>, Box<Rule>),
    Or(Box<Rule>, Box<Rule>),
    Eq(Field, String),
    NotEq(Field, String),
    StartsWith(Field, String),
    Contains(Field, String),
    EndsWith(Field, String),
    Matches(Field, Regex),
}

impl Rule {
    pub fn uses_title(&self) -> bool {
        match self {
            Self::And(left, right) | Self::Or(left, right) => {
                left.uses_title() || right.uses_title()
            }
            Self::Eq(field, _)
            | Self::NotEq(field, _)
            | Self::StartsWith(field, _)
            | Self::Contains(field, _)
            | Self::EndsWith(field, _)
            | Self::Matches(field, _) => {
                matches!(field, Field::Title)
            }
        }
    }

    pub fn parse(input: &str) -> anyhow::Result<Self> {
        match expr(input) {
            Ok(("", matcher)) => Ok(matcher),
            Ok((rest, _matcher)) => Err(anyhow!("Incomplete parse: {}", rest)),
            Err(e) => Err(e.to_owned().into()),
        }
    }
}

impl Matcher for Rule {
    fn matches(&self, activity: &Activity) -> bool {
        match self {
            Rule::And(left, right) => left.matches(activity) && right.matches(activity),
            Rule::Or(left, right) => left.matches(activity) || right.matches(activity),
            Rule::Eq(field, token) => field.get_from(activity) == token,
            Rule::NotEq(field, token) => field.get_from(activity) != token,
            Rule::StartsWith(field, token) => field.get_from(activity).starts_with(token),
            Rule::Contains(field, token) => field.get_from(activity).contains(token),
            Rule::EndsWith(field, token) => field.get_from(activity).ends_with(token),
            Rule::Matches(field, re) => re.is_match(field.get_from(activity)),
        }
    }
}

impl Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rule::And(left, right) => write!(f, "{} and {}", left, right),
            Rule::Or(left, right) => write!(f, "{} or {}", left, right),
            Rule::Eq(field, token) => write!(f, "{} == '{}'", field.name(), token),
            Rule::NotEq(field, token) => write!(f, "{} != '{}'", field.name(), token),
            Rule::StartsWith(field, token) => {
                write!(f, "{} starts with '{}'", field.name(), token)
            }
            Rule::Contains(field, token) => write!(f, "{} contains '{}'", field.name(), token),
            Rule::EndsWith(field, token) => write!(f, "{} ends with '{}'", field.name(), token),
            Rule::Matches(field, re) => write!(f, "{} matches '{}'", field.name(), re.as_str()),
        }
    }
}

// Expr ::= Disj
// Disj ::= Conj ('or' Conj)*
// Conj ::= Comp ('and' Comp)*
// Comp ::= Var '==' Term
//        | Var '!=' Term
//        | Var 'starts' 'with' Term
//        | Var 'ends' 'with' Term
//        | Var 'contains' Term
//        | Var 'matches' Term
// Var ::= 'exe' | 'name'
// Term ::= '\'' .* '\''
type Input<'a> = &'a str;
type Parsed<'a, T> = nom::IResult<Input<'a>, T>;

fn space(s: Input) -> Parsed<Input> {
    nom::character::complete::multispace0(s)
}

fn key<'a>(
    word: Input<'a>,
) -> impl Parser<Input<'a>, Output = Input<'a>, Error = nom::error::Error<Input<'a>>> {
    preceded(space, tag(word))
}

fn expr(input: Input) -> Parsed<Rule> {
    disj(input)
}

fn disj(input: Input) -> Parsed<Rule> {
    let (input, lhs) = conj(input)?;
    let mut lhs = Some(lhs);
    fold_many0(
        preceded(key("or"), conj),
        move || lhs.take().unwrap(),
        |lhs, rhs| Rule::Or(Box::new(lhs), Box::new(rhs)),
    )
    .parse(input)
}

fn conj(input: Input) -> Parsed<Rule> {
    let (input, lhs) = comp(input)?;
    let mut lhs = Some(lhs);
    fold_many0(
        preceded(key("and"), comp),
        move || lhs.take().unwrap(),
        |lhs, rhs| Rule::And(Box::new(lhs), Box::new(rhs)),
    )
    .parse(input)
}

fn comp(input: Input) -> Parsed<Rule> {
    alt((eq, not_eq, starts_with, contains, ends_with, matches)).parse(input)
}

fn eq(input: Input) -> Parsed<Rule> {
    let (rest, (field, term)) = separated_pair(field, key("=="), term).parse(input)?;
    Ok((rest, Rule::Eq(field, term.to_owned())))
}

fn not_eq(input: Input) -> Parsed<Rule> {
    let (rest, (field, term)) = separated_pair(field, key("!="), term).parse(input)?;
    Ok((rest, Rule::NotEq(field, term.to_owned())))
}

fn starts_with(input: Input) -> Parsed<Rule> {
    let (rest, (field, term)) =
        separated_pair(field, pair(key("starts"), key("with")), term).parse(input)?;
    Ok((rest, Rule::StartsWith(field, term.to_owned())))
}

fn ends_with(input: Input) -> Parsed<Rule> {
    let (rest, (field, term)) =
        separated_pair(field, pair(key("ends"), key("with")), term).parse(input)?;
    Ok((rest, Rule::EndsWith(field, term.to_owned())))
}

fn contains(input: Input) -> Parsed<Rule> {
    let (rest, (field, term)) = separated_pair(field, key("contains"), term).parse(input)?;
    Ok((rest, Rule::Contains(field, term.to_owned())))
}

fn matches(input: Input) -> Parsed<Rule> {
    let (rest, (field, re)) =
        separated_pair(field, key("matches"), map_res(term, Regex::new)).parse(input)?;
    Ok((rest, Rule::Matches(field, re)))
}

fn field(input: Input) -> Parsed<Field> {
    map_opt(alt((key("exe"), key("title"))), |field| match field {
        "exe" => Some(Field::Exe),
        "title" => Some(Field::Title),
        _ => None,
    })
    .parse(input)
}

fn term(input: Input) -> Parsed<Input> {
    delimited(
        key("'"),
        escaped(take_until("'"), '\\', one_of("'")),
        tag("'"),
    )
    .parse(input)
}

#[cfg(test)]
mod tests {
    use super::{Matcher, Rule};
    use crate::activity::Activity;

    fn activity_with_title(title: &str) -> Activity {
        Activity {
            pid: 123,
            exe: "TEST_EXE.exe".to_owned(),
            title: title.to_owned(),
        }
    }

    fn activity_with_exe(exe: &str) -> Activity {
        Activity {
            pid: 321,
            exe: exe.to_owned(),
            title: "TEST_TITLE".to_owned(),
        }
    }

    #[test]
    fn exe_eq() {
        let matcher = Rule::parse("exe == 'kekus.exe'").unwrap();
        assert!(!matcher.matches(&activity_with_title("kekus.exe")));
        assert!(matcher.matches(&activity_with_exe("kekus.exe")));
    }

    #[test]
    fn title_eq() {
        let matcher = Rule::parse("title == 'kekus'").unwrap();
        assert!(!matcher.matches(&activity_with_exe("kekus")));
        assert!(matcher.matches(&activity_with_title("kekus")));
    }

    #[test]
    fn exe_eq_or_title_eq() {
        let matcher = Rule::parse("exe == 'kekus.exe' or title == 'kekus'").unwrap();
        assert!(matcher.matches(&activity_with_exe("kekus.exe")));
        assert!(matcher.matches(&activity_with_title("kekus")));
        assert!(!matcher.matches(&activity_with_exe("alloe.exe")));
        assert!(!matcher.matches(&activity_with_title("arbue")));
    }

    #[test]
    fn exe_ends_with() {
        let matcher = Rule::parse("exe ends with 'firefox.exe'").unwrap();
        assert!(matcher.matches(&activity_with_exe("firefox.exe")));
        assert!(matcher.matches(&activity_with_exe(
            "C:\\Program Files\\firefox\\firefox.exe"
        )));
        assert!(!matcher.matches(&activity_with_exe("C:\\firefox.exe\\actually_a_directory")));
    }
}
