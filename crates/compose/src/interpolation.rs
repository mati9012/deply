use std::collections::BTreeSet;

use crate::Variables;

const MAX_DEPTH: usize = 8;
const MAX_VALUE_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum InterpolationError {
    Invalid,
    TooLong,
    Required(String),
}

pub struct Interpolation<'a> {
    pub variables: &'a Variables,
    pub missing: BTreeSet<String>,
}

impl Interpolation<'_> {
    pub fn expand(&mut self, text: &str) -> Result<String, InterpolationError> {
        self.expand_nested(text, 0)
    }

    fn expand_nested(&mut self, text: &str, depth: usize) -> Result<String, InterpolationError> {
        if depth > MAX_DEPTH {
            return Err(InterpolationError::Invalid);
        }
        let mut expanded = String::with_capacity(text.len());
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('$') {
            expanded.push_str(before);
            if let Some(after) = after.strip_prefix('$') {
                expanded.push('$');
                rest = after;
            } else if let Some(after) = after.strip_prefix('{') {
                let end = closing_brace(after).ok_or(InterpolationError::Invalid)?;
                expanded.push_str(&self.expression(&after[..end], depth)?);
                rest = &after[end + 1..];
            } else {
                let end = name_length(after);
                if end == 0 {
                    return Err(InterpolationError::Invalid);
                }
                expanded.push_str(&self.value(&after[..end]));
                rest = &after[end..];
            }
            if expanded.len() > MAX_VALUE_BYTES {
                return Err(InterpolationError::TooLong);
            }
        }
        expanded.push_str(rest);
        Ok(expanded)
    }

    fn expression(&mut self, expression: &str, depth: usize) -> Result<String, InterpolationError> {
        let (name, operation) = expression.split_at(name_length(expression));
        if name.is_empty() {
            return Err(InterpolationError::Invalid);
        }
        if operation.is_empty() {
            return Ok(self.value(name));
        }
        let (counts_empty, operation) = match operation.strip_prefix(':') {
            Some(operation) => (false, operation),
            None => (true, operation),
        };
        let value = self
            .variables
            .get(name)
            .filter(|value| counts_empty || !value.is_empty())
            .cloned();
        if let Some(default) = operation.strip_prefix('-') {
            value.map_or_else(|| self.expand_nested(default, depth + 1), Ok)
        } else if operation.starts_with('?') {
            value.ok_or_else(|| InterpolationError::Required(name.to_owned()))
        } else if let Some(replacement) = operation.strip_prefix('+') {
            match value {
                Some(_) => self.expand_nested(replacement, depth + 1),
                None => Ok(String::new()),
            }
        } else {
            Err(InterpolationError::Invalid)
        }
    }

    fn value(&mut self, name: &str) -> String {
        self.variables.get(name).cloned().unwrap_or_else(|| {
            self.missing.insert(name.to_owned());
            String::new()
        })
    }
}

fn name_length(text: &str) -> usize {
    if text.starts_with(|first: char| first.is_ascii_digit()) {
        return 0;
    }
    text.bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        .count()
}

fn closing_brace(text: &str) -> Option<usize> {
    let mut depth = 0_usize;
    let mut previous = ' ';
    for (position, character) in text.char_indices() {
        match character {
            '{' if previous == '$' => depth += 1,
            '}' if depth == 0 => return Some(position),
            '}' => depth -= 1,
            _ => {}
        }
        previous = character;
    }
    None
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{Interpolation, InterpolationError};
    use crate::Variables;

    fn expand(text: &str) -> Result<String, InterpolationError> {
        let variables = Variables::from([
            ("NAME".to_owned(), "deply".to_owned()),
            ("EMPTY".to_owned(), String::new()),
            ("TRICKY".to_owned(), "${NAME}$$".to_owned()),
        ]);
        Interpolation {
            variables: &variables,
            missing: BTreeSet::new(),
        }
        .expand(text)
    }

    #[test]
    fn follows_the_rules_of_compose() {
        for (text, expected) in [
            ("plain", "plain"),
            ("$NAME-${NAME}", "deply-deply"),
            ("$$NAME", "$NAME"),
            ("${EMPTY:-x}${EMPTY-y}", "x"),
            ("${NONE:-a${NAME:-b}c}", "adeplyc"),
            ("${NAME:+set}${EMPTY:+no}${EMPTY+yes}", "setyes"),
            ("${NAME:?needed}", "deply"),
            ("a${NONE}b", "ab"),
        ] {
            assert_eq!(expand(text).as_deref(), Ok(expected), "{text}");
        }
    }

    #[test]
    fn never_expands_the_value_of_a_variable() {
        assert_eq!(expand("$TRICKY").as_deref(), Ok("${NAME}$$"));
    }

    #[test]
    fn refuses_broken_and_missing_values() {
        assert_eq!(
            expand("${NONE:?needed}"),
            Err(InterpolationError::Required("NONE".to_owned()))
        );
        for text in ["${", "${}", "${NAME", "${NAME/x}", "$1", "a $ b", "${-x}"] {
            assert_eq!(expand(text), Err(InterpolationError::Invalid), "{text}");
        }
        let nested = format!("{}{}", "${X:-".repeat(50), "}".repeat(50));
        assert_eq!(expand(&nested), Err(InterpolationError::Invalid));
    }
}
