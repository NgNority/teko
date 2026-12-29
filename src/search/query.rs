//! Reading a search as typed: tags and filters, joined by spaces for "and",
//! `or` and `~`, turned round by `-`, and grouped with parentheses.
//!
//! Many tags have parentheses of their own, such as `saber_(fate)`, and some are
//! made of them, such as `:)`. So a parenthesis only groups where it cannot be
//! part of a tag the library knows.

use std::ops::Range;

use jiff::tz::TimeZone;

use super::filter::{self, Filter};
use super::sort::Order;

/// How deep parentheses may go.
const DEEPEST: usize = 32;

/// Something in a search that could not be understood.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// The bytes of the search text it is about.
    pub span: Range<usize>,
    pub message: String,
}

#[derive(Debug, PartialEq)]
pub enum Node {
    All(Vec<Node>),
    Any(Vec<Node>),
    Not(Box<Node>),
    /// A tag's name, or a pattern with `*` for several.
    Tag {
        name: String,
        span: Range<usize>,
    },
    /// What `tagger:` names, other than `any` and `none`. A pattern with `*`
    /// for several. Like a tag, it has to exist.
    Tagger {
        name: String,
        span: Range<usize>,
    },
    Filter(Filter),
}

#[derive(Debug)]
pub struct Query {
    /// `None` finds everything.
    pub expr: Option<Node>,
    pub order: Order,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sign {
    Plain,
    /// `-`
    Not,
    /// `~`
    Either,
}

#[derive(Debug)]
enum Token<'a> {
    Open(Sign),
    Close,
    Or,
    Term(Sign, &'a str),
}

struct Placed<'a> {
    token: Token<'a>,
    span: Range<usize>,
}

/// Parses `text`. `known` says whether a lowercase word is a tag or an alias.
/// What is wrong is added to `problems`, and left out of the result.
pub fn parse(
    text: &str,
    known: &dyn Fn(&str) -> bool,
    zone: &TimeZone,
    problems: &mut Vec<Problem>,
) -> Query {
    let tokens = split(text, known, problems);
    let mut parser = Parser {
        tokens: &tokens,
        next: 0,
        zone,
        problems,
        order: None,
    };
    let expr = parser.any(false);
    // `split` only closes what it opened, so nothing is left over.
    debug_assert_eq!(parser.next, tokens.len());
    Query {
        expr,
        order: parser.order.unwrap_or_default(),
    }
}

/// Cuts the text into terms and the marks between them.
fn split<'a>(
    text: &'a str,
    known: &dyn Fn(&str) -> bool,
    problems: &mut Vec<Problem>,
) -> Vec<Placed<'a>> {
    let known = |word: &str| known(&word.to_lowercase());
    let mut tokens = Vec::new();
    // Where each open group began.
    let mut open: Vec<usize> = Vec::new();
    let mut at = 0;
    loop {
        at += text[at..].len() - text[at..].trim_start().len();
        if at == text.len() {
            break;
        }
        let start = at;
        let sign = match text.as_bytes()[at] {
            b'-' => Sign::Not,
            b'~' => Sign::Either,
            _ => Sign::Plain,
        };
        if sign != Sign::Plain {
            at += 1;
        }
        let word = &text[at..at + word_length(&text[at..])];
        if word.is_empty() {
            problems.push(Problem {
                span: start..at,
                message: format!("nothing follows `{}`", &text[start..at]),
            });
            continue;
        }
        if word.starts_with('(') && !known_with_closers(word, &known) {
            at += 1;
            if open.len() == DEEPEST {
                problems.push(Problem {
                    span: start..at,
                    message: "too many parentheses inside one another".to_owned(),
                });
                // Nothing after this could be grouped as meant.
                break;
            }
            open.push(start);
            tokens.push(Placed {
                token: Token::Open(sign),
                span: start..at,
            });
            continue;
        }

        // Parentheses at the end that close groups rather than belong to the
        // word.
        let trailing = word.len() - word.trim_end_matches(')').len();
        // Those inside quotes count for nothing, and none after them can be
        // part of the quoted text.
        let unmatched = if quote(word).is_some() {
            trailing
        } else {
            let closing = word.matches(')').count();
            closing
                .saturating_sub(word.matches('(').count())
                .min(trailing)
        };
        let closers = (0..=trailing.min(open.len()))
            .find(|&n| n < word.len() && known(&word[..word.len() - n]))
            .unwrap_or(unmatched);
        let grouping = closers.min(open.len());
        let stray = closers - grouping;
        let word = &word[..word.len() - grouping - stray];
        let end = at + word.len();

        if !word.is_empty() {
            let token = if sign == Sign::Plain && word.eq_ignore_ascii_case("or") {
                Token::Or
            } else {
                Token::Term(sign, word)
            };
            tokens.push(Placed {
                token,
                span: start..end,
            });
        } else if sign != Sign::Plain {
            problems.push(Problem {
                span: start..at,
                message: format!("nothing follows `{}`", &text[start..at]),
            });
        }
        at = end;
        for _ in 0..grouping {
            open.pop();
            tokens.push(Placed {
                token: Token::Close,
                span: at..at + 1,
            });
            at += 1;
        }
        if stray > 0 {
            problems.push(Problem {
                span: at..at + stray,
                message: "there is no `(` for this `)`".to_owned(),
            });
            at += stray;
        }
    }
    // Close what was left open, so that the rest can still be checked.
    for start in open.into_iter().rev() {
        problems.push(Problem {
            span: start..text.len(),
            message: "this `(` is never closed".to_owned(),
        });
        tokens.push(Placed {
            token: Token::Close,
            span: text.len()..text.len(),
        });
    }
    tokens
}

/// Where the `order:` terms of a search are, as typed.
pub fn order_terms(text: &str) -> Vec<Range<usize>> {
    let mut terms = Vec::new();
    let mut at = 0;
    loop {
        at += text[at..].len() - text[at..].trim_start().len();
        if at == text.len() {
            return terms;
        }
        let end = at + word_length(&text[at..]);
        let word = text[at..end].trim_start_matches(['-', '~', '(']);
        if word
            .get(..6)
            .is_some_and(|head| head.eq_ignore_ascii_case("order:"))
        {
            let start = end - word.len();
            terms.push(start..start + word.trim_end_matches(')').len());
        }
        at = end;
    }
}

/// `text` with the tag `name` also asked for, or left out if `exclude`. A term
/// asking for the opposite is taken out. `order:` stays at the end.
pub fn with_term(text: &str, name: &str, exclude: bool, known: &dyn Fn(&str) -> bool) -> String {
    let (mut body, orders) = without_orders(text);

    // What is asked of every picture: the terms outside all parentheses, unless
    // an `or` out there makes them choices.
    let mut depth = 0usize;
    let mut choices = false;
    let mut same = false;
    let mut opposite = Vec::new();
    let wanted = name.to_lowercase();
    for placed in split(&body, known, &mut Vec::new()) {
        match placed.token {
            Token::Open(_) => depth += 1,
            Token::Close => depth -= 1,
            Token::Or if depth == 0 => choices = true,
            Token::Term(sign, word) if depth == 0 && word.to_lowercase() == wanted => match sign {
                Sign::Plain if !exclude => same = true,
                Sign::Not if exclude => same = true,
                Sign::Plain | Sign::Not => opposite.push(placed.span),
                Sign::Either => {}
            },
            Token::Or | Token::Term(..) => {}
        }
    }
    if choices || !same {
        if choices {
            body = format!("({body})");
        } else {
            for span in opposite.into_iter().rev() {
                // The span starts at the sign.
                let start = body[..span.start].trim_end().len();
                body.replace_range(start..span.end, "");
            }
            body = body.trim().to_owned();
        }
        if !body.is_empty() {
            body.push(' ');
        }
        if exclude {
            body.push('-');
        }
        body.push_str(name);
    }
    with_orders(body, &orders)
}

/// `text` with everything in `added`, itself a search, asked for too. Its tags
/// go in one by one, as with [`with_term`]. With `or`, `~` or parentheses in
/// it, it goes in whole, to mean what it did alone. An `order:` in it takes the
/// place of the one in `text`.
pub fn with_terms(text: &str, added: &str, known: &dyn Fn(&str) -> bool) -> String {
    let (added, order) = without_orders(added);
    let (mut body, mut orders) = without_orders(text);
    if !order.is_empty() {
        orders = order;
    }

    let tokens = split(&added, known, &mut Vec::new());
    let plain = tokens
        .iter()
        .all(|placed| matches!(placed.token, Token::Term(Sign::Plain | Sign::Not, _)));
    if plain {
        for placed in tokens {
            if let Token::Term(sign, word) = placed.token {
                body = with_term(&body, word, sign == Sign::Not, known);
            }
        }
    } else if body.is_empty() {
        body = added;
    } else {
        // `or` out here would split what is there from what is added, and `~`
        // would join the two.
        let loose = outside_groups(&tokens, |token| {
            matches!(token, Token::Or | Token::Term(Sign::Either, _))
        });
        let choices = split(&body, known, &mut Vec::new());
        if outside_groups(&choices, |token| matches!(token, Token::Or)) {
            body = format!("({body})");
        }
        body = if loose {
            format!("{body} ({added})")
        } else {
            format!("{body} {added}")
        };
    }
    with_orders(body, &orders)
}

/// Whether `test` holds for any token outside all parentheses.
fn outside_groups(tokens: &[Placed], test: impl Fn(&Token) -> bool) -> bool {
    let mut depth = 0usize;
    tokens.iter().any(|placed| match placed.token {
        Token::Open(_) => {
            depth += 1;
            false
        }
        Token::Close => {
            depth -= 1;
            false
        }
        ref token => depth == 0 && test(token),
    })
}

/// The search without its `order:` terms, and those, in the order typed.
fn without_orders(text: &str) -> (String, Vec<&str>) {
    let mut body = text.to_owned();
    let mut orders = Vec::new();
    for term in order_terms(text).into_iter().rev() {
        orders.push(&text[term.clone()]);
        let start = body[..term.start].trim_end().len();
        body.replace_range(start..term.end, "");
    }
    orders.reverse();
    (body.trim().to_owned(), orders)
}

/// `body` with the `order:` terms at its end again.
fn with_orders(mut body: String, orders: &[&str]) -> String {
    for order in orders {
        body.push(' ');
        body.push_str(order);
    }
    body.trim().to_owned()
}

/// How far the word at the start of `text` goes: to the next space, not counting
/// spaces inside the quotes of `name:"..."` and `folder:"..."`.
fn word_length(text: &str) -> usize {
    let after = match quote(text) {
        Some(start) => match text[start.len()..].find('"') {
            Some(end) => start.len() + end + 1,
            None => return text.len(),
        },
        None => 0,
    };
    after
        + text[after..]
            .find(char::is_whitespace)
            .unwrap_or(text.len() - after)
}

/// The `name:"` or `folder:"` that `text` starts with.
fn quote(text: &str) -> Option<&'static str> {
    ["name:\"", "folder:\""].into_iter().find(|start| {
        text.get(..start.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(start))
    })
}

fn known_with_closers(word: &str, known: &dyn Fn(&str) -> bool) -> bool {
    let mut word = word;
    loop {
        if known(word) {
            return true;
        }
        match word.strip_suffix(')') {
            Some(shorter) => word = shorter,
            None => return false,
        }
    }
}

struct Parser<'t, 'a> {
    tokens: &'t [Placed<'a>],
    next: usize,
    zone: &'t TimeZone,
    problems: &'t mut Vec<Problem>,
    order: Option<Order>,
}

impl<'t> Parser<'t, '_> {
    fn peek(&self) -> Option<&'t Placed<'t>> {
        self.tokens.get(self.next)
    }

    fn report(&mut self, span: Range<usize>, message: impl Into<String>) {
        self.problems.push(Problem {
            span,
            message: message.into(),
        });
    }

    /// Runs of terms joined by `or`, which binds less tightly than a space.
    /// `inside` says a `-` covers this part.
    fn any(&mut self, inside: bool) -> Option<Node> {
        let mut choices = Vec::new();
        // The span of the last `or`, until something follows it.
        let mut or: Option<Range<usize>> = None;
        loop {
            let before = self.next;
            let choice = self.all(inside);
            let empty = self.next == before;
            choices.extend(choice);
            match self.peek() {
                Some(Placed {
                    token: Token::Or,
                    span,
                }) => {
                    if empty {
                        self.report(span.clone(), "nothing comes before this `or`");
                    }
                    or = Some(span.clone());
                    self.next += 1;
                }
                _ => {
                    if let Some(span) = or
                        && empty
                    {
                        self.report(span, "nothing comes after this `or`");
                    }
                    break;
                }
            }
        }
        match choices.len() {
            0 | 1 => choices.pop(),
            _ => Some(Node::Any(choices)),
        }
    }

    /// Terms that must all match. Those marked `~` count as one, which any of
    /// them satisfies.
    fn all(&mut self, inside: bool) -> Option<Node> {
        let mut terms = Vec::new();
        let mut either = Vec::new();
        while let Some(Placed { token, span }) = self.peek() {
            let (sign, node) = match *token {
                // `split` only closes what it opened, so a close is always the
                // end of the group being read.
                Token::Or | Token::Close => break,
                Token::Term(sign, word) => {
                    self.next += 1;
                    (sign, self.term(word, sign, span.clone(), inside))
                }
                Token::Open(sign) => {
                    self.next += 1;
                    let before = self.next;
                    let node = self.any(inside || sign == Sign::Not);
                    let empty = self.next == before;
                    let close = self.peek().map(|placed| placed.span.end);
                    // The close.
                    self.next += 1;
                    if empty {
                        self.report(
                            span.start..close.unwrap_or(span.end),
                            "there is nothing inside these parentheses",
                        );
                    }
                    (sign, node)
                }
            };
            let Some(node) = node else { continue };
            match sign {
                Sign::Plain => terms.push(node),
                Sign::Not => terms.push(Node::Not(Box::new(node))),
                Sign::Either => either.push(node),
            }
        }
        match either.len() {
            0 | 1 => terms.append(&mut either),
            _ => terms.push(Node::Any(either)),
        }
        match terms.len() {
            0 | 1 => terms.pop(),
            _ => Some(Node::All(terms)),
        }
    }

    fn term(&mut self, word: &str, sign: Sign, span: Range<usize>, inside: bool) -> Option<Node> {
        let word = word.to_lowercase();
        let filter = word
            .split_once(':')
            .filter(|(key, _)| filter::KEYS.contains(key));
        let Some((key, value)) = filter else {
            return Some(Node::Tag { name: word, span });
        };
        if key == "order" {
            if inside || sign != Sign::Plain {
                self.report(span, "`order:` cannot be turned round with `-` or `~`");
            } else if self.order.is_some() {
                self.report(span, "there can be only one `order:`");
            } else {
                match Order::parse(value) {
                    Ok(order) => self.order = Some(order),
                    Err(message) => self.report(span, message),
                }
            }
            return None;
        }
        if key == "tagger" && !matches!(value, "" | "any" | "none") {
            let name = value.to_owned();
            return Some(Node::Tagger { name, span });
        }
        match filter::parse(key, value, self.zone) {
            Ok(filter) => Some(Node::Filter(filter)),
            Err(message) => {
                self.report(span, message);
                None
            }
        }
    }
}
