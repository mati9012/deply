use std::{collections::BTreeSet, time::Duration};

use serde_json::{Map, Value};

use crate::{
    RepositoryFiles, Variables,
    interpolation::{Interpolation, InterpolationError},
};

const MAX_PROBLEMS: usize = 50;
const MAX_SHOWN_NAME: usize = 64;

#[derive(PartialEq, Eq)]
pub enum FoundFile {
    Present(String),
    Absent,
    Unread,
}

pub struct Reader<'a> {
    pub interpolation: Interpolation<'a>,
    pub problems: Vec<String>,
    pub notes: BTreeSet<String>,
    pub missing_files: BTreeSet<String>,
    files: &'a RepositoryFiles,
}

impl<'a> Reader<'a> {
    pub fn new(variables: &'a Variables, files: &'a RepositoryFiles) -> Self {
        Self {
            interpolation: Interpolation {
                variables,
                missing: BTreeSet::new(),
            },
            problems: Vec::new(),
            notes: BTreeSet::new(),
            missing_files: BTreeSet::new(),
            files,
        }
    }

    pub fn file(&mut self, path: &str) -> Option<String> {
        let found = self.optional_file(path);
        if found == FoundFile::Absent {
            self.reject(&shown(path), "is not in the repository.");
        }
        match found {
            FoundFile::Present(text) => Some(text),
            FoundFile::Absent | FoundFile::Unread => None,
        }
    }

    pub fn optional_file(&mut self, path: &str) -> FoundFile {
        match self.files.get(path) {
            Some(Some(text)) => FoundFile::Present(text.clone()),
            Some(None) => FoundFile::Absent,
            None => {
                self.missing_files.insert(path.to_owned());
                FoundFile::Unread
            }
        }
    }

    pub fn section(&mut self, file: &mut Map<String, Value>, key: &str) -> Map<String, Value> {
        match file.remove(key) {
            Some(Value::Object(object)) => object,
            None | Some(Value::Null) => Map::new(),
            Some(_) => {
                self.reject(key, "must be a list of settings.");
                Map::new()
            }
        }
    }

    pub fn reject(&mut self, place: &str, reason: &str) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(format!("{place}: {reason}"));
        }
    }

    pub fn ignore_key(&mut self, place: &str, key: &str, value: &Value) {
        if !is_blank(value) && !key.starts_with("x-") {
            self.note(
                &format!("{place}.{}", shown(key)),
                "has no effect in Deply.",
            );
        }
    }

    pub fn note(&mut self, place: &str, text: &str) {
        self.notes.insert(format!("{place}: {text}"));
    }

    pub fn expand_all(&mut self, place: &str, value: &mut Value) {
        match value {
            Value::String(text) => match self.interpolation.expand(text) {
                Ok(expanded) => *text = expanded,
                Err(InterpolationError::Invalid) => {
                    self.reject(
                        place,
                        "has an invalid ${…} expression. Write $$ for a plain $.",
                    );
                }
                Err(InterpolationError::TooLong) => self.reject(place, "is too long."),
                Err(InterpolationError::Required(name)) => self.reject(
                    place,
                    &format!("needs the variable {name}. Add it in the environment."),
                ),
            },
            Value::Array(items) => {
                for (position, item) in items.iter_mut().enumerate() {
                    self.expand_all(&format!("{place}[{position}]"), item);
                }
            }
            Value::Object(entries) => {
                for (key, entry) in entries {
                    self.expand_all(&format!("{place}.{}", shown(key)), entry);
                }
            }
            _ => {}
        }
    }

    pub fn object<'v>(&mut self, place: &str, value: &'v Value) -> Option<&'v Map<String, Value>> {
        let object = value.as_object();
        if object.is_none() && !value.is_null() {
            self.reject(place, "must be a list of settings.");
        }
        object
    }

    pub fn text(&mut self, place: &str, value: &Value) -> Option<String> {
        let text = scalar(value).filter(|text| !text.contains('\0'));
        if text.is_none() {
            self.reject(place, "must be a single text value.");
        }
        text
    }

    pub fn checked_text(
        &mut self,
        place: &str,
        value: &Value,
        is_valid: fn(&str) -> bool,
    ) -> Option<String> {
        let text = self.text(place, value)?;
        if is_valid(&text) {
            return Some(text);
        }
        self.reject(place, "has a value that is not allowed.");
        None
    }

    pub fn texts(&mut self, place: &str, value: &Value) -> Vec<String> {
        let Some(items) = value.as_array() else {
            self.reject(place, "must be a list.");
            return Vec::new();
        };
        items
            .iter()
            .enumerate()
            .filter_map(|(position, item)| self.text(&format!("{place}[{position}]"), item))
            .collect()
    }

    pub fn one_or_more(&mut self, place: &str, value: &Value) -> Vec<String> {
        match value {
            Value::Null => Vec::new(),
            Value::Array(_) => self.texts(place, value),
            _ => self.text(place, value).into_iter().collect(),
        }
    }

    pub fn words(&mut self, place: &str, value: &Value) -> Option<Vec<String>> {
        match value {
            Value::Null => None,
            Value::String(text) => {
                let words = shlex::split(text);
                if words.is_none() {
                    self.reject(place, "has an unclosed quote.");
                }
                words
            }
            _ => Some(self.texts(place, value)),
        }
    }

    pub fn variables(&mut self, place: &str, value: &Value) -> Variables {
        let mut entries: Vec<(String, Option<String>)> = Vec::new();
        match value {
            Value::Null => {}
            Value::Object(object) => {
                for (name, value) in object {
                    let place = format!("{place}.{}", shown(name));
                    let value = match value {
                        Value::Null => None,
                        _ => self.text(&place, value),
                    };
                    entries.push((name.clone(), value));
                }
            }
            _ => {
                for entry in self.texts(place, value) {
                    entries.push(match entry.split_once('=') {
                        Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
                        None => (entry, None),
                    });
                }
            }
        }
        let mut variables = Variables::new();
        for (name, value) in entries {
            if name.is_empty() || name.contains(['=', '\0', ',', ' ', '\n']) {
                self.reject(place, "has a name that is not allowed.");
                continue;
            }
            let value = value.or_else(|| self.interpolation.variables.get(&name).cloned());
            match value {
                Some(value) => {
                    variables.insert(name, value);
                }
                None => {
                    self.note(place, "a variable without a value is not set in Deply.");
                }
            }
        }
        variables
    }

    pub fn is_true(&mut self, place: &str, value: &Value) -> bool {
        match scalar(value).as_deref() {
            Some("true") => true,
            Some("false" | "") => false,
            _ => {
                self.reject(place, "must be true or false.");
                false
            }
        }
    }

    pub fn duration(&mut self, place: &str, value: &Value) -> Option<Duration> {
        let text = self.text(place, value)?;
        let duration = read_duration(&text);
        if duration.is_none() {
            self.reject(
                place,
                "must be a time such as 30s or 1m30s, up to one hour.",
            );
        }
        duration
    }
}

pub fn shown(name: &str) -> String {
    name.escape_debug().take(MAX_SHOWN_NAME).collect()
}

pub fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::Null => Some(String::new()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => Some(text.clone()),
        Value::Array(_) | Value::Object(_) => None,
    }
}

pub fn is_blank(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::String(text) => text.is_empty() || text == "false",
        Value::Array(items) => items.is_empty(),
        Value::Object(entries) => entries.is_empty(),
        _ => false,
    }
}

fn read_duration(text: &str) -> Option<Duration> {
    const LONGEST: Duration = Duration::from_hours(1);
    let mut total = Duration::ZERO;
    let mut rest = text;
    while !rest.is_empty() {
        let digits = rest.find(|next: char| !next.is_ascii_digit())?;
        let amount: u32 = rest[..digits].parse().ok()?;
        let units = &rest[digits..];
        let length = units
            .find(|next: char| next.is_ascii_digit())
            .unwrap_or(units.len());
        let unit = match &units[..length] {
            "us" => Duration::from_micros(1),
            "ms" => Duration::from_millis(1),
            "s" => Duration::from_secs(1),
            "m" => Duration::from_mins(1),
            "h" => Duration::from_hours(1),
            _ => return None,
        };
        total = total.checked_add(unit.checked_mul(amount)?)?;
        rest = &units[length..];
    }
    (!text.is_empty() && total <= LONGEST).then_some(total)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::read_duration;

    #[test]
    fn reads_durations() {
        assert_eq!(read_duration("1m30s"), Some(Duration::from_secs(90)));
        assert_eq!(read_duration("500ms"), Some(Duration::from_millis(500)));
        for text in ["", "10", "s", "1d", "-1s", "2h", "99999999999s", "1.5s"] {
            assert_eq!(read_duration(text), None, "{text}");
        }
    }
}
