const MAX_LINE_BYTES: usize = 2048;

#[derive(Default)]
pub struct LineBuffer {
    pending: Vec<u8>,
}

impl LineBuffer {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        for byte in bytes {
            if *byte == b'\n' {
                lines.extend(self.take());
            } else if self.pending.len() < MAX_LINE_BYTES {
                self.pending.push(*byte);
            }
        }
        lines
    }

    pub fn take(&mut self) -> Option<String> {
        let line = clean(&String::from_utf8_lossy(&std::mem::take(&mut self.pending)));
        (!line.trim().is_empty()).then_some(line)
    }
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
    use super::{LineBuffer, MAX_LINE_BYTES};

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
    fn limits_line_length() {
        let mut buffer = LineBuffer::default();
        let lines = buffer.push(&[vec![b'a'; 10_000], vec![b'\n']].concat());
        assert_eq!(lines[0].len(), MAX_LINE_BYTES);
    }
}
