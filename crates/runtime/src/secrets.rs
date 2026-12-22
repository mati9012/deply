const HIDDEN: &str = "••••••";
const SHORTEST_HIDDEN_VALUE: usize = 6;

#[derive(Default)]
pub struct HiddenValues {
    fragments: Vec<String>,
}

impl HiddenValues {
    pub fn new<'a>(secrets: impl IntoIterator<Item = &'a str>) -> Self {
        let mut fragments: Vec<String> = secrets
            .into_iter()
            .flat_map(str::lines)
            .map(str::trim)
            .filter(|fragment| fragment.len() >= SHORTEST_HIDDEN_VALUE)
            .map(str::to_owned)
            .collect();
        fragments.sort_by_key(|fragment| std::cmp::Reverse(fragment.len()));
        Self { fragments }
    }

    pub fn longest(&self) -> usize {
        self.fragments.first().map_or(0, String::len)
    }

    pub fn hide(&self, line: String) -> String {
        self.fragments
            .iter()
            .fold(line, |line, fragment| line.replace(fragment, HIDDEN))
    }
}

#[cfg(test)]
mod tests {
    use super::HiddenValues;

    #[test]
    fn hides_every_line_of_a_secret_and_the_longest_match_first() {
        let hidden =
            HiddenValues::new(["abcdef", "abcdef-long", "first line\nsecond line", "short"]);
        let hide = |line: &str| hidden.hide(line.to_owned());
        assert_eq!(hide("a=abcdef-long b=abcdef"), "a=•••••• b=••••••");
        assert_eq!(hide("key: second line"), "key: ••••••");
        assert_eq!(hide("short circuit"), "short circuit");
    }
}
