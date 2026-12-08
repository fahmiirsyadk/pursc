//! Cryptographic digests, HMAC, constant-time comparison, secure random bytes, and RFC 4122 UUIDs.
use super::*;
use crate::buffer::int_of;
use ring::{digest, hmac, rand::{SecureRandom, SystemRandom}};
use std::fmt::Write as _;
use subtle::ConstantTimeEq;
use uuid::{Uuid, Variant};

unsafe fn str_out(s: &str) -> u64 { new_str(&[s.as_bytes()]) }

fn hex_bytes(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn digest_hex(alg: &'static digest::Algorithm, input: &[u8]) -> String {
    hex_bytes(digest::digest(alg, input).as_ref())
}

fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    let k = hmac::Key::new(hmac::HMAC_SHA256, key);
    hex_bytes(hmac::sign(&k, msg).as_ref())
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

fn validate_uuid(s: &str) -> bool {
    s.len() == 36
        && Uuid::try_parse(s).is_ok_and(|u| {
            u.is_nil() || u.is_max() || ((1..=8).contains(&u.get_version_num()) && u.get_variant() == Variant::RFC4122)
        })
}

fn uuid_named(name: &str, ns: &str, ver: u8) -> Result<String, &'static str> {
    let ns = Uuid::try_parse(ns).map_err(|_| "UUID: invalid namespace UUID")?;
    let u = if ver == 3 { Uuid::new_v3(&ns, name.as_bytes()) } else { Uuid::new_v5(&ns, name.as_bytes()) };
    Ok(u.to_string())
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crypto_sha256(s: u64) -> u64 {
    str_out(&digest_hex(&digest::SHA256, &utf8(s)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crypto_sha512(s: u64) -> u64 {
    str_out(&digest_hex(&digest::SHA512, &utf8(s)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crypto_hmac_sha256(key: u64, msg: u64) -> u64 {
    str_out(&hmac_sha256_hex(&utf8(key), &utf8(msg)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crypto_timing_safe_eq(a: u64, b: u64) -> u64 {
    if ct_eq(&utf8(a), &utf8(b)) { TRUE } else { FALSE }
}

crate::effect_fn!(rt_crypto_random_bytes_hex, crypto_random_bytes_hex_code(n) {
    let len = int_of(n);
    if len < 0 { throw("Pursc.Crypto.randomBytesHex: negative length") }
    let mut buf = vec![0u8; len as usize];
    if SystemRandom::new().fill(&mut buf).is_err() {
        throw("Pursc.Crypto: random generation failed")
    }
    str_out(&hex_bytes(&buf))
});

crate::effect_fn!(rt_uuid_v4, uuid_v4_code() {
    str_out(&Uuid::new_v4().to_string())
});

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_uuid_validate(s: u64) -> u64 {
    if validate_uuid(&text(s)) { TRUE } else { FALSE }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_uuid_v3(name: u64, ns: u64) -> u64 {
    match uuid_named(&text(name), &text(ns), 3) {
        Ok(u) => str_out(&u),
        Err(m) => throw(m),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_uuid_v5(name: u64, ns: u64) -> u64 {
    match uuid_named(&text(name), &text(ns), 5) {
        Ok(u) => str_out(&u),
        Err(m) => throw(m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crypto_and_uuid_vectors() {
        assert_eq!(
            digest_hex(&digest::SHA256, b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            digest_hex(&digest::SHA512, b"abc"),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(
            hmac_sha256_hex(b"key", b"The quick brown fox jumps over the lazy dog"),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
        let dns = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
        assert_eq!(uuid_named("python.org", dns, 3).unwrap(), "6fa459ea-ee8a-3ca4-894e-db77e160355e");
        assert_eq!(uuid_named("python.org", dns, 5).unwrap(), "886313e1-3b8a-5372-9b90-0c9aee199e5d");
        let u4 = Uuid::new_v4().to_string();
        assert!(validate_uuid(&u4));
        assert!(validate_uuid("00000000-0000-0000-0000-000000000000"));
        assert!(validate_uuid("ffffffff-ffff-ffff-ffff-ffffffffffff"));
        assert!(!validate_uuid("not-a-uuid"));
        assert!(ct_eq(b"secret", b"secret"));
        assert!(!ct_eq(b"secret", b"secrex"));
        assert!(!ct_eq(b"a", b"ab"));
    }
}
