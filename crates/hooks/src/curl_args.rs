//! One argument of a `curl` or `wget` line, its `$` variables still apart
//! from its text ([`crate::curl_line`]).

use crate::config::is_env_name;
use crate::split::{Piece, expand};
use crate::template::Var;

/// Why a line is not a web hook. The text never quotes an argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The program is neither `curl` nor `wget`.
    Program,
    Because(String),
}

pub(crate) fn because<T>(why: &str) -> Result<T, Refused> {
    Err(Refused::Because(why.to_owned()))
}

const ENVIRONMENT: &str = "a $variable of the server's environment is not read into a web hook, except as the whole \
                           value of a header (write ${NAME} in the file: the loader fills it)";

/// An expanded argument.
#[derive(Clone)]
pub(crate) struct Arg(Vec<Piece>);

impl Arg {
    pub(crate) fn expand(word: &str) -> Result<Self, Refused> {
        expand(word).map(Self).map_err(|e| Refused::Because(e.to_owned()))
    }

    /// The text before the first variable.
    pub(crate) fn head(&self) -> &str {
        match self.0.first() {
            Some(Piece::Text(text)) => text,
            _ => "",
        }
    }

    /// The whole argument when it holds no variable.
    pub(crate) fn literal(&self) -> Option<&str> {
        match self.0.as_slice() {
            [] => Some(""),
            [Piece::Text(text)] => Some(text),
            _ => None,
        }
    }

    pub(crate) fn starts_with(&self, prefix: &str) -> bool {
        self.head().starts_with(prefix)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The argument after `n` bytes of its leading text, if anything is left.
    pub(crate) fn after(&self, n: usize) -> Option<Self> {
        let head = self.head().get(n..)?;
        let mut pieces = Vec::new();
        if !head.is_empty() {
            pieces.push(Piece::Text(head.to_owned()));
        }
        pieces.extend(self.0.iter().skip(1).cloned());
        (!pieces.is_empty()).then_some(Self(pieces))
    }

    /// `Name: value`, the name written in the line itself.
    pub(crate) fn header(&self) -> Option<(String, Self)> {
        let head = self.head();
        if head.starts_with('@') {
            return None;
        }
        let (name, _) = head.split_once(':')?;
        let mut value = self.after(name.len() + 1).unwrap_or(Self(Vec::new()));
        if let Some(Piece::Text(text)) = value.0.first_mut() {
            *text = text.trim_start_matches([' ', '\t']).to_owned();
            if text.is_empty() {
                value.0.remove(0);
            }
        }
        Some((name.to_owned(), value))
    }

    /// The name of the environment variable this argument is all of.
    pub(crate) fn environment(&self) -> Option<String> {
        match self.0.as_slice() {
            [Piece::Variable(name)] if Var::from_mtx(name).is_none() && is_env_name(name) => Some(name.clone()),
            _ => None,
        }
    }

    /// The argument as a template: the text as it is (`{` doubled so that it
    /// stays a brace) and MediaMTX's variables as `${NAME}`.
    pub(crate) fn template(&self) -> Result<String, Refused> {
        let mut out = String::new();
        for piece in &self.0 {
            match piece {
                Piece::Text(text) => out.push_str(&text.replace('{', "{{")),
                Piece::Variable(name) if Var::from_mtx(name).is_some() => {
                    out.push_str("${");
                    out.push_str(name);
                    out.push('}');
                }
                Piece::Variable(_) => return because(ENVIRONMENT),
            }
        }
        Ok(out)
    }

    /// The argument as fixed text.
    pub(crate) fn text(&self) -> Result<String, Refused> {
        self.literal().map(str::to_owned).ok_or_else(|| Refused::Because("a variable in a Content-Type".to_owned()))
    }

    /// Drops the first `#` and what follows it.
    pub(crate) fn cut_fragment(&mut self) -> bool {
        for index in 0..self.0.len() {
            if let Some(Piece::Text(text)) = self.0.get_mut(index)
                && let Some(at) = text.find('#')
            {
                text.truncate(at);
                self.0.truncate(index + 1);
                return true;
            }
        }
        false
    }

    /// Whether curl would read `{ }` or `[ ]` of this address as a glob: a
    /// brace anywhere, a bracket after the authority (before it, an IPv6
    /// address).
    pub(crate) fn globs(&self) -> bool {
        let text: String = self
            .0
            .iter()
            .map(|piece| match piece {
                Piece::Text(text) => text.as_str(),
                Piece::Variable(_) => "v",
            })
            .collect();
        let rest = text.split_once("://").map_or(text.as_str(), |(_, rest)| rest);
        let path = rest.find(['/', '?']).and_then(|at| rest.get(at..)).unwrap_or("");
        text.contains(['{', '}']) || path.contains(['[', ']'])
    }
}
