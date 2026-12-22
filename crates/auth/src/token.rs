use sha2::{Digest, Sha256};

const SESSION_TOKEN_BYTES: usize = 32;
const SETUP_CODE_LENGTH: usize = 12;
const SETUP_CODE_GROUP: usize = 4;
const SETUP_CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

pub struct SecretToken(String);

impl SecretToken {
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

pub fn generate_session_token() -> Result<SecretToken, getrandom::Error> {
    let mut bytes = [0_u8; SESSION_TOKEN_BYTES];
    getrandom::fill(&mut bytes)?;
    Ok(SecretToken(hex::encode(bytes)))
}

pub fn generate_setup_code() -> Result<SecretToken, getrandom::Error> {
    let mut bytes = [0_u8; SETUP_CODE_LENGTH];
    getrandom::fill(&mut bytes)?;
    let mut code = String::new();
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 && index % SETUP_CODE_GROUP == 0 {
            code.push('-');
        }
        code.push(char::from(
            SETUP_CODE_ALPHABET[usize::from(*byte) % SETUP_CODE_ALPHABET.len()],
        ));
    }
    Ok(SecretToken(code))
}

#[must_use]
pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

#[must_use]
pub fn hash_setup_code(code: &str) -> String {
    let normalized: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_uppercase())
        .collect();
    hash_token(&normalized)
}

#[cfg(test)]
mod tests {
    use super::{generate_session_token, generate_setup_code, hash_setup_code};

    #[test]
    fn setup_code_ignores_case_and_separators() {
        assert_eq!(hash_setup_code("8k7f 2m9q"), hash_setup_code("8K7F-2M9Q"));
        assert_ne!(hash_setup_code("8K7F-2M9Q"), hash_setup_code("8K7F-2M9R"));
    }

    #[test]
    fn generates_distinct_secrets_of_the_expected_shape() -> Result<(), getrandom::Error> {
        assert_eq!(generate_setup_code()?.expose().len(), 14);
        assert_eq!(generate_session_token()?.expose().len(), 64);
        assert_ne!(
            generate_session_token()?.expose(),
            generate_session_token()?.expose()
        );
        Ok(())
    }
}
