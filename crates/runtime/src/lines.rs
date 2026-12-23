use crate::secrets::HiddenValues;

const MAX_LINE_BYTES: usize = 2048;

#[derive(Default)]
pub struct LineBuffer {
    pending: Vec<u8>,
    hidden: HiddenValues,
}

impl LineBuffer {
    pub fn new(hidden: HiddenValues) -> Self {
        Self {
            pending: Vec::new(),
            hidden,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        for byte in bytes {
            if *byte == b'\n' {
                lines.extend(self.take());
            } else if self.pending.len() < MAX_LINE_BYTES + self.hidden.longest() {
                self.pending.push(*byte);
            }
        }
        lines
    }

    pub fn take(&mut self) -> Option<String> {
        readable_line(&std::mem::take(&mut self.pending), &self.hidden)
    }
}

pub fn readable_line(bytes: &[u8], hidden: &HiddenValues) -> Option<String> {
    let visible = &bytes[..bytes.len().min(MAX_LINE_BYTES + hidden.longest())];
    let mut line = hidden.hide(clean(&String::from_utf8_lossy(visible)));
    line.truncate(line.floor_char_boundary(MAX_LINE_BYTES));
    (!line.trim().is_empty()).then_some(line)
}

fn clean(line: &str) -> String {
    let mut cleaned = String::with_capacity(line.len());
    let mut characters = line.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\u{1b}' {
            if characters.next_if_eq(&'[').is_some() {
                while characters
                    .next()
                    .is_some_and(|next| !('@'..='~').contains(&next))
                {}
            }
        } else if character == '\t' || !character.is_control() {
            cleaned.push(character);
        }
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::{LineBuffer, MAX_LINE_BYTES, readable_line};
    use crate::secrets::HiddenValues;

    #[test]
    fn joins_chunks_and_splits_lines() {
        let mut buffer = LineBuffer::default();
        assert!(buffer.push(b"hel").is_empty());
        assert_eq!(buffer.push(b"lo\n\nworld\r\nend"), ["hello", "world"]);
        assert_eq!(buffer.take().as_deref(), Some("end"));
        assert_eq!(buffer.take(), None);
    }

    #[test]
    fn strips_terminal_control_sequences_and_null_bytes() {
        let mut buffer = LineBuffer::default();
        assert_eq!(
            buffer.push(b"\x1b[31mred\x1b[0m\x00\x07 text\n"),
            ["red text"]
        );
    }

    #[test]
    fn hides_secrets_cut_by_the_length_limit() {
        let hidden = HiddenValues::new(["secret-value"]);
        let line = format!("{}secret-value", "a".repeat(MAX_LINE_BYTES - 6));
        let readable = readable_line(line.as_bytes(), &hidden).unwrap_or_default();
        assert!(readable.len() <= MAX_LINE_BYTES && !readable.contains("secret"));
    }

    #[test]
    fn limits_line_length() {
        let mut buffer = LineBuffer::default();
        let lines = buffer.push(&[vec![b'a'; 10_000], vec![b'\n']].concat());
        assert_eq!(lines[0].len(), MAX_LINE_BYTES);
    }
}
