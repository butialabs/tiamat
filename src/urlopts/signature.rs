use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use super::Error;

type HmacSha256 = Hmac<Sha256>;

const NONCE: usize = 12;
const TAG: usize = 16;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Key {
    pub key: Vec<u8>,
    pub salt: Vec<u8>,
}

fn mac(k: &Key, path: &str) -> HmacSha256 {
    let mut m =
        <HmacSha256 as KeyInit>::new_from_slice(&k.key).expect("HMAC accepts any key length");
    m.update(&k.salt);
    m.update(path.as_bytes());
    m
}

/// base64url(HMAC-SHA256(key, salt + path)), as imgproxy.
pub fn sign(k: &Key, path: &str) -> String {
    B64.encode(mac(k, path).finalize().into_bytes())
}

/// Checks sig against every key; with no keys and allow_unsigned, anything passes.
pub fn verify(keys: &[Key], allow_unsigned: bool, sig: &str, path: &str) -> Result<(), Error> {
    if keys.is_empty() {
        return if allow_unsigned {
            Ok(())
        } else {
            Err(Error::BadSignature)
        };
    }
    if let Ok(got) = B64.decode(sig.trim_end_matches('='))
        && got.len() == 32
        && keys.iter().any(|k| mac(k, path).verify_slice(&got).is_ok())
    {
        return Ok(());
    }
    if allow_unsigned && matches!(sig, "_" | "unsafe" | "insecure") {
        return Ok(());
    }
    Err(Error::BadSignature)
}

fn cipher(key: &[u8]) -> Result<Aes256Gcm, Error> {
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| Error::InvalidUrl("encryption key must be 32 bytes".into()))
}

/// AES-256-GCM with an HMAC-derived nonce, so a path always yields the same URL.
pub fn encrypt(key: &[u8], plain: &str) -> Result<String, Error> {
    let c = cipher(key)?;
    let mut m = <HmacSha256 as KeyInit>::new_from_slice(key).expect("any key length");
    m.update(b"tiamat-path-nonce\x00");
    m.update(plain.as_bytes());
    let digest = m.finalize().into_bytes();
    let nonce = &digest[..NONCE];
    let sealed = c
        .encrypt(
            &Nonce::try_from(nonce).expect("12-byte nonce"),
            plain.as_bytes(),
        )
        .map_err(|_| Error::Decrypt)?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&sealed);
    Ok(B64.encode(out))
}

pub fn decrypt(key: &[u8], enc: &str) -> Result<String, Error> {
    let c = cipher(key).map_err(|_| Error::Decrypt)?;
    let raw = B64
        .decode(enc.trim_end_matches('='))
        .map_err(|_| Error::Decrypt)?;
    if raw.len() < NONCE + TAG {
        return Err(Error::Decrypt);
    }
    let plain = c
        .decrypt(
            &Nonce::try_from(&raw[..NONCE]).expect("12-byte nonce"),
            &raw[NONCE..],
        )
        .map_err(|_| Error::Decrypt)?;
    String::from_utf8(plain).map_err(|_| Error::Decrypt)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn key() -> Vec<u8> {
        hex::decode("a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90").unwrap()
    }

    // Vector from imgproxy's security/signature_test.go (it signs "asd" as "/asd").
    #[test]
    fn sign_imgproxy_compatible() {
        let k = Key {
            key: b"test-key".to_vec(),
            salt: b"test-salt".to_vec(),
        };
        let want = "oWaL7QoW5TsgbuiS9-5-DI8S3Ibbo1gdB2SteJh3a20";
        assert_eq!(sign(&k, "/asd"), want);
        verify(&[k], false, want, "/asd").unwrap();
    }

    #[test]
    fn verify_rules() {
        let old = Key {
            key: b"old-key".to_vec(),
            salt: b"s1".to_vec(),
        };
        let cur = Key {
            key: b"new-key".to_vec(),
            salt: b"s2".to_vec(),
        };
        let keys = [cur.clone(), old.clone()];
        let p = "/w:100/a.jpg";
        assert!(
            verify(&keys, false, &sign(&old, p), p).is_ok(),
            "rotated key rejected"
        );
        assert_eq!(
            verify(&keys, false, &sign(&cur, p), "/w:200/a.jpg"),
            Err(Error::BadSignature)
        );
        assert_eq!(verify(&keys, false, "_", p), Err(Error::BadSignature));
        assert!(verify(&[], true, "_", p).is_ok());
        assert!(verify(&[], false, "_", p).is_err());
    }

    #[test]
    fn encrypt_round_trip() {
        let key = key();
        let long = format!("x/{}", "\0".repeat(100));
        for p in ["a.jpg", "samples/2024/über café.png", long.as_str()] {
            let e1 = encrypt(&key, p).unwrap();
            assert_eq!(
                e1,
                encrypt(&key, p).unwrap(),
                "must be deterministic for CDN caching"
            );
            assert_eq!(decrypt(&key, &e1).unwrap(), p);
        }
        assert!(decrypt(&key, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").is_err());
    }

    // Flipping any bit fails with the same generic error, never another path.
    #[test]
    fn encrypted_path_is_tamper_proof() {
        let key = key();
        let enc = encrypt(&key, "wm/logo.png").unwrap();
        let raw = B64.decode(&enc).unwrap();
        for i in 0..raw.len() {
            let mut b = raw.clone();
            b[i] ^= 1;
            assert_eq!(
                decrypt(&key, &B64.encode(&b)),
                Err(Error::Decrypt),
                "byte {i}"
            );
        }
        assert_eq!(decrypt(&key, "short"), Err(Error::Decrypt));
    }

    // A fixed vector: URLs already published must keep decrypting.
    #[test]
    fn published_ciphertext_still_decrypts() {
        let key = key();
        let enc = encrypt(&key, "secret/dir/a.jpg").unwrap();
        assert_eq!(enc, GO_ENC);
    }

    const GO_ENC: &str = "r_fs6NQ4mR66auUQ31hPh-2HhTNE5Ez0wXvMutJ0U0udn_iRjCTiNtr9sCo";
}
