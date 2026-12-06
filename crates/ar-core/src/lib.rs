pub mod config;
pub mod error;
pub mod feature_matrix;
pub mod rbac;
pub mod types;

pub use config::PlatformConfig;
pub use error::{ArError, ArResult};
pub use feature_matrix::{FeatureParityEntry, FeatureStatus, default_feature_matrix};
pub use rbac::{Permission, RoleName};
pub use types::*;

use sha2::{Digest, Sha256};

/// Compute lowercase hex SHA-256 digest of a byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Generate a URL-safe random Base62 slug of length `len` using a deterministic/timestamp-free UUID v4 entropy source.
pub fn generate_short_slug(len: usize) -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut out = String::with_capacity(len);
    while out.len() < len {
        let u = uuid::Uuid::new_v4();
        for &b in u.as_bytes() {
            if out.len() == len {
                break;
            }
            out.push(ALPHABET[(b as usize) % ALPHABET.len()] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn short_slug_has_expected_length_and_charset() {
        let slug = generate_short_slug(10);
        assert_eq!(slug.len(), 10);
        assert!(slug.chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
