//! The small arithmetic language of `x`, `y` and `alpha`: numbers, `+ - * /`,
//! parentheses, a table of names and a table of pure functions. Anything else
//! (a `:` or `,` outside a call, a quote, `st()`/`ld()` registers, `rand`,
//! `%`) is refused, and what is accepted is written back with no white space
//! so that it is one canonical text.

use thiserror::Error;

/// Longest expression, in bytes, as the plan says.
pub(super) const MAX_BYTES: usize = 120;

/// Deepest nesting of parentheses and calls.
const MAX_DEPTH: usize = 12;

/// Pure functions of FFmpeg's expression language: name, fewest and most arguments.
pub(super) const FUNCTIONS: [(&str, usize, usize); 20] = [
    ("abs", 1, 1),
    ("between", 3, 3),
    ("ceil", 1, 1),
    ("clip", 3, 3),
    ("cos", 1, 1),
    ("eq", 2, 2),
    ("floor", 1, 1),
    ("gt", 2, 2),
    ("gte", 2, 2),
    ("if", 2, 3),
    ("ifnot", 2, 3),
    ("lt", 2, 2),
    ("lte", 2, 2),
    ("max", 2, 2),
    ("min", 2, 2),
    ("mod", 2, 2),
    ("not", 1, 1),
    ("round", 1, 1),
    ("sin", 1, 1),
    ("trunc", 1, 1),
];

/// Why a text is not an expression of the language.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExprError {
    /// More than [`MAX_BYTES`].
    #[error("longer than 120 bytes")]
    TooLong,
    /// A character the language does not have.
    #[error("the character {0:?} is not part of the expression language")]
    Character(char),
    /// A name the option does not offer.
    #[error("unknown name {0:?}")]
    Name(String),
    /// A function the table does not have.
    #[error("unknown function {0:?}")]
    Function(String),
    /// A function given too few or too many arguments.
    #[error("{0}() takes {1} argument(s)")]
    Arity(&'static str, String),
    /// The text stops, or a token stands, where a value was needed.
    #[error("a value was expected here")]
    Expected,
    /// Text left over after a whole expression.
    #[error("unexpected text after the expression")]
    Trailing,
    /// Parentheses nested deeper than [`MAX_DEPTH`].
    #[error("nested more than 12 deep")]
    Depth,
    /// A number the language cannot read.
    #[error("not a number: {0:?}")]
    Number(String),
}

struct Parser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    names: &'a [&'a str],
    out: String,
}

/// The expression `src` written canonically (no white space), if it is one
/// of the language over the names given.
///
/// # Errors
///
/// The first thing wrong with the text.
pub(super) fn canonical(src: &str, names: &[&str]) -> Result<String, ExprError> {
    if src.len() > MAX_BYTES {
        return Err(ExprError::TooLong);
    }
    let mut parser = Parser { chars: src.chars().peekable(), names, out: String::new() };
    parser.sum(0)?;
    parser.skip_space();
    if parser.chars.peek().is_some() {
        return Err(ExprError::Trailing);
    }
    Ok(parser.out)
}

impl Parser<'_> {
    fn skip_space(&mut self) {
        while self.chars.next_if(|c| *c == ' ').is_some() {}
    }

    /// `term (('+' | '-') term)*`
    fn sum(&mut self, depth: usize) -> Result<(), ExprError> {
        self.product(depth)?;
        loop {
            self.skip_space();
            match self.chars.next_if(|c| matches!(c, '+' | '-')) {
                Some(op) => {
                    self.out.push(op);
                    self.product(depth)?;
                }
                None => return Ok(()),
            }
        }
    }

    /// `factor (('*' | '/') factor)*`
    fn product(&mut self, depth: usize) -> Result<(), ExprError> {
        self.factor(depth)?;
        loop {
            self.skip_space();
            match self.chars.next_if(|c| matches!(c, '*' | '/')) {
                Some(op) => {
                    self.out.push(op);
                    self.factor(depth)?;
                }
                None => return Ok(()),
            }
        }
    }

    /// `'-' factor | number | name | function '(' sum (',' sum)* ')' | '(' sum ')'`
    fn factor(&mut self, depth: usize) -> Result<(), ExprError> {
        if depth > MAX_DEPTH {
            return Err(ExprError::Depth);
        }
        self.skip_space();
        match self.chars.peek().copied() {
            None => Err(ExprError::Expected),
            Some('-') => {
                self.chars.next();
                self.out.push('-');
                self.factor(depth + 1)
            }
            Some('(') => {
                self.chars.next();
                self.out.push('(');
                self.sum(depth + 1)?;
                self.close()
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() || c == '_' => self.word(depth),
            Some(c) => Err(ExprError::Character(c)),
        }
    }

    fn close(&mut self) -> Result<(), ExprError> {
        self.skip_space();
        match self.chars.next() {
            Some(')') => {
                self.out.push(')');
                Ok(())
            }
            Some(c) => Err(ExprError::Character(c)),
            None => Err(ExprError::Expected),
        }
    }

    fn number(&mut self) -> Result<(), ExprError> {
        let mut text = String::new();
        while let Some(c) = self.chars.next_if(|c| c.is_ascii_digit() || *c == '.') {
            text.push(c);
        }
        let digits = text.chars().filter(char::is_ascii_digit).count();
        if text.len() > 12 || digits == 0 || text.matches('.').count() > 1 {
            return Err(ExprError::Number(text));
        }
        self.out.push_str(&text);
        Ok(())
    }

    fn word(&mut self, depth: usize) -> Result<(), ExprError> {
        let mut word = String::new();
        while let Some(c) = self.chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '_') {
            word.push(c);
        }
        self.skip_space();
        if self.chars.peek() != Some(&'(') {
            if !self.names.contains(&word.as_str()) {
                return Err(ExprError::Name(word));
            }
            self.out.push_str(&word);
            return Ok(());
        }
        let &(name, least, most) =
            FUNCTIONS.iter().find(|(name, _, _)| *name == word).ok_or_else(|| ExprError::Function(word.clone()))?;
        self.chars.next();
        self.out.push_str(name);
        self.out.push('(');
        let mut count = 1;
        self.sum(depth + 1)?;
        loop {
            self.skip_space();
            if self.chars.next_if_eq(&',').is_none() {
                break;
            }
            self.out.push(',');
            count += 1;
            self.sum(depth + 1)?;
        }
        if count < least || count > most {
            let want = if least == most { least.to_string() } else { format!("{least} to {most}") };
            return Err(ExprError::Arity(name, want));
        }
        self.close()
    }
}

#[cfg(test)]
#[path = "expr_tests.rs"]
mod tests;
