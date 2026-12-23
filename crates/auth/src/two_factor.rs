use ring::hmac::{HMAC_SHA1_FOR_LEGACY_USE_ONLY, Key, sign};

const SECRET_BYTES: usize = 20;
const STEP_SECONDS: i64 = 30;
const ACCEPTED_DRIFT: i64 = 1;
const CODE_LENGTH: usize = 6;
const CODE_RANGE: u32 = 1_000_000;
const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub struct TwoFactorSecret(Vec<u8>);

impl TwoFactorSecret {
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = vec![0; SECRET_BYTES];
        getrandom::fill(&mut bytes)?;
        Ok(Self(bytes))
    }

    #[must_use]
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn encoded(&self) -> String {
        self.0
            .chunks(5)
            .flat_map(|chunk| {
                let mut group = [0; 8];
                group[3..3 + chunk.len()].copy_from_slice(chunk);
                let bits = u64::from_be_bytes(group);
                let characters = (chunk.len() * 8).div_ceil(5);
                (0..characters).map(move |index| {
                    let value = (bits >> (35 - 5 * index)) & 31;
                    char::from(BASE32_ALPHABET[usize::try_from(value).unwrap_or_default()])
                })
            })
            .collect()
    }

    #[must_use]
    pub fn matching_step(&self, code: &str, unix_time: i64) -> Option<i64> {
        let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        if code.len() != CODE_LENGTH || !code.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let code: u32 = code.parse().ok()?;
        let current = unix_time / STEP_SECONDS;
        (current - ACCEPTED_DRIFT..=current + ACCEPTED_DRIFT)
            .find(|step| self.code_at(*step) == code)
    }

    fn code_at(&self, step: i64) -> u32 {
        let key = Key::new(HMAC_SHA1_FOR_LEGACY_USE_ONLY, &self.0);
        let signature = sign(&key, &step.to_be_bytes());
        let digest = signature.as_ref();
        let offset = usize::from(digest[digest.len() - 1] & 0x0f);
        let truncated = digest[offset..offset + 4]
            .iter()
            .fold(0, |value, byte| (value << 8) | u32::from(*byte));
        (truncated & 0x7fff_ffff) % CODE_RANGE
    }
}

#[cfg(test)]
mod tests {
    use super::TwoFactorSecret;

    fn secret() -> TwoFactorSecret {
        TwoFactorSecret::from_bytes(b"12345678901234567890".to_vec())
    }

    #[test]
    fn follows_the_published_test_vectors() {
        for (time, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(
                secret().matching_step(code, time),
                Some(time / 30),
                "{time}"
            );
        }
        assert_eq!(secret().encoded(), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(
            TwoFactorSecret::from_bytes(b"foob".to_vec()).encoded(),
            "MZXW6YQ"
        );
    }

    #[test]
    fn accepts_only_neighbouring_steps_and_plain_digits() {
        assert_eq!(secret().matching_step("287 082", 30 + 59), Some(1));
        assert_eq!(secret().matching_step("287082", 60 + 60), None);
        for code in ["", "28708", "2870820", "+87082", "28708a", "٢٨٧٠٨٢"] {
            assert_eq!(secret().matching_step(code, 59), None, "{code}");
        }
    }
}
