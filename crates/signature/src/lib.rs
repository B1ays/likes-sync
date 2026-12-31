//! The signature of a release: the program installs only what is signed with its key.
//! GitHub Actions sign the list of checksums (release.yml) with a key that is kept in the
//! secrets of the repository, encrypted; its password is a secret too.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, UnparsedPublicKey};

/// The list of checksums among the files of a release, and the signature of it.
pub const SUMS: &str = "SHA256SUMS.txt";
pub const SIGNATURE: &str = "SHA256SUMS.txt.sig";

/// The keys this build of the program trusts.
pub fn keys() -> Vec<Vec<u8>> {
    let built_in = include_str!("../update-keys.txt").lines();
    // one more in a build to try updates with
    built_in.chain(option_env!("LIKES_SYNC_UPDATE_KEY")).filter_map(key).collect()
}

fn key(line: &str) -> Option<Vec<u8>> {
    STANDARD.decode(line.trim()).ok().filter(|k| k.len() == 32)
}

/// Whether `signature`, base64 as it is in the file, was made for `sums` with one of `keys`.
pub fn is_signed(sums: &[u8], signature: &str, keys: &[Vec<u8>]) -> bool {
    STANDARD.decode(signature.trim()).is_ok_and(|s| {
        keys.iter().any(|k| UnparsedPublicKey::new(&ED25519, k).verify(sums, &s).is_ok())
    })
}

/// The checksum of the file `name` in the list, in lower-case hex. The version is part of
/// the name, so an old signed list does not fit a new release.
pub fn sum_of<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.split_once(' ')?;
        (file.trim_start_matches([' ', '*']).trim_end() == name && sum.len() == 64).then_some(sum)
    })
}

#[cfg(test)]
mod tests {
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair as _};

    use super::*;

    #[test]
    fn only_the_right_key_and_list_pass() {
        let pair = || {
            let made = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
            Ed25519KeyPair::from_pkcs8(made.as_ref()).unwrap()
        };
        let (own, other) = (pair(), pair());
        let key = |p: &Ed25519KeyPair| p.public_key().as_ref().to_vec();
        let signature = STANDARD.encode(own.sign(b"list")) + "\n";
        assert!(is_signed(b"list", &signature, &[key(&other), key(&own)]));
        assert!(!is_signed(b"list", &signature, &[key(&other)]));
        assert!(!is_signed(b"lisT", &signature, &[key(&own)]));
        assert!(!is_signed(b"list", "", &[key(&own)]));
        assert!(!is_signed(b"list", &signature, &[]));
    }

    #[test]
    fn the_file_has_only_keys() {
        let lines = include_str!("../update-keys.txt").lines();
        let mut lines = lines.filter(|l| !l.starts_with('#')).peekable();
        assert!(lines.peek().is_some());
        assert!(lines.all(|l| key(l).is_some()));
    }

    #[test]
    fn a_checksum_is_found_by_the_whole_name() {
        let sum = "a".repeat(64);
        let list = format!("{sum}  x-0.4.0.zip\r\n{} *y.zip\nshort  z.zip\n", "b".repeat(64));
        assert_eq!(sum_of(&list, "x-0.4.0.zip"), Some(sum.as_str()));
        assert!(sum_of(&list, "y.zip").is_some());
        for missing in ["0.4.0.zip", "z.zip", ""] {
            assert_eq!(sum_of(&list, missing), None);
        }
    }
}
