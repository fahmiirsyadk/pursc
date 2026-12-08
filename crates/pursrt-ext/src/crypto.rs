//! Cryptographic digests, HMAC, constant-time comparison, Base64URL, AES-256-GCM AEAD, scrypt, CSPRNG, and UUIDs.
use super::*;
use crate::buffer::{data, int_of, new_buf};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM},
    digest, hmac,
    rand::{SecureRandom, SystemRandom},
};
use scrypt::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Params as ScryptParams, Scrypt,
};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::atomic::{compiler_fence, Ordering};
use subtle::ConstantTimeEq;
use tokio::sync::oneshot;
use uuid::{Uuid, Variant};

const SCRYPT_DEFAULT_LOG_N: u8 = 15;
const SCRYPT_DEFAULT_R: u32 = 8;
const SCRYPT_DEFAULT_P: u32 = 1;
const SCRYPT_DEFAULT_LEN: usize = 32;
const SCRYPT_MIN_LOG_N: u8 = 10;
const SCRYPT_MAX_LOG_N: u8 = 17;
const SCRYPT_MAX_R: u32 = 16;
const SCRYPT_MAX_P: u32 = 4;
const SCRYPT_MAX_MEM: u64 = 128 * 1024 * 1024;
const SCRYPT_MIN_SALT: usize = 8;
const SCRYPT_MAX_SALT: usize = 64;
const SCRYPT_MIN_DK: usize = 16;
const SCRYPT_MAX_DK: usize = 64;

static mut CANCELERS: BTreeMap<i64, oneshot::Sender<()>> = BTreeMap::new();
static mut NEXT_CID: i64 = 0;

fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

unsafe fn str_out(s: &str) -> u64 { new_str(&[s.as_bytes()]) }

unsafe fn maybe_val(just: u64, nothing: u64, val: Option<Own>) -> u64 {
    match val {
        Some(cell) => {
            inc(just);
            rt_apply(just, cell.into_raw())
        }
        None => nothing,
    }
}

unsafe fn maybe_str(just: u64, nothing: u64, v: Option<String>) -> u64 {
    maybe_val(just, nothing, v.map(|s| Own(str_out(&s))))
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn random_bytes<const N: usize>() -> Result<[u8; N], &'static str> {
    let mut buf = [0u8; N];
    SystemRandom::new().fill(&mut buf).map_err(|_| "Pursc.Crypto: random generation failed")?;
    Ok(buf)
}

fn decode_hex_key(hex: &str) -> Result<[u8; 32], &'static str> {
    let b = hex.as_bytes();
    if b.len() != 64 {
        return Err("Pursc.Crypto: AES-256 key must be 64 hex characters");
    }
    let hex_nibble = |c: u8| match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        _ => Err("Pursc.Crypto: invalid hex character in key"),
    };
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = (hex_nibble(b[2 * i])? << 4) | hex_nibble(b[2 * i + 1])?;
    }
    Ok(out)
}

fn aead_key_from_bytes(raw: &[u8]) -> Result<LessSafeKey, &'static str> {
    if raw.len() != 32 {
        return Err("Pursc.Crypto: invalid AES-256 key");
    }
    let uk = UnboundKey::new(&AES_256_GCM, raw).map_err(|_| "Pursc.Crypto: invalid AES-256 key")?;
    Ok(LessSafeKey::new(uk))
}

fn encrypt_aes_gcm(key_bytes: &[u8], plaintext: &[u8]) -> Result<String, &'static str> {
    let key = aead_key_from_bytes(key_bytes)?;
    let nonce_bytes: [u8; 12] = random_bytes()?;
    let mut full = Vec::with_capacity(12 + plaintext.len() + 16);
    full.extend_from_slice(&nonce_bytes);
    full.extend_from_slice(plaintext);
    let tag = key
        .seal_in_place_separate_tag(Nonce::assume_unique_for_key(nonce_bytes), Aad::empty(), &mut full[12..])
        .map_err(|_| "Pursc.Crypto: encryption failed")?;
    full.extend_from_slice(tag.as_ref());
    Ok(URL_SAFE_NO_PAD.encode(&full))
}

fn decrypt_aes_gcm(key_bytes: &[u8], token: &str) -> Option<String> {
    let key = aead_key_from_bytes(key_bytes).ok()?;
    let mut raw = URL_SAFE_NO_PAD.decode(token).ok()?;
    if raw.len() < 12 + 16 {
        return None;
    }
    let nonce_bytes: [u8; 12] = raw[..12].try_into().ok()?;
    let pt = key.open_in_place(Nonce::assume_unique_for_key(nonce_bytes), Aad::empty(), &mut raw[12..]).ok()?;
    String::from_utf8(pt.to_vec()).ok()
}

fn hash_password_with(password: &[u8], log_n: u8, r: u32, p: u32) -> Result<String, &'static str> {
    let salt_bytes: [u8; 16] = random_bytes()?;
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|_| "Pursc.Crypto: salt encoding failed")?;
    let params = ScryptParams::new(log_n, r, p, SCRYPT_DEFAULT_LEN).map_err(|_| "Pursc.Crypto: scrypt params failed")?;
    Scrypt
        .hash_password_customized(password, None, None, params, salt.as_salt())
        .map(|ph| ph.to_string())
        .map_err(|_| "Pursc.Crypto: scrypt hashing failed")
}

fn hash_password(password: &[u8]) -> Result<String, &'static str> {
    hash_password_with(password, SCRYPT_DEFAULT_LOG_N, SCRYPT_DEFAULT_R, SCRYPT_DEFAULT_P)
}

fn valid_scrypt_bounds(params: ScryptParams) -> bool {
    (SCRYPT_MIN_LOG_N..=SCRYPT_MAX_LOG_N).contains(&params.log_n())
        && (1..=SCRYPT_MAX_R).contains(&params.r())
        && (1..=SCRYPT_MAX_P).contains(&params.p())
        && 128u64
            .checked_mul(1u64 << params.log_n())
            .and_then(|v| v.checked_mul(params.r() as u64))
            .is_some_and(|m| m <= SCRYPT_MAX_MEM)
}

fn verify_password(password: &[u8], stored: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored) else { return false };
    if parsed.algorithm != scrypt::ALG_ID || parsed.version.is_some() {
        return false;
    }
    if parsed.params.get("ln").is_none() || parsed.params.get("r").is_none() || parsed.params.get("p").is_none() {
        return false;
    }
    let Ok(params) = ScryptParams::try_from(&parsed) else { return false };
    if !valid_scrypt_bounds(params) {
        return false;
    }
    let mut salt_buf = [0u8; SCRYPT_MAX_SALT];
    let Some(salt_len) = parsed.salt.and_then(|s| s.decode_b64(&mut salt_buf).ok()).map(|b| b.len()) else {
        return false;
    };
    let Some(dk_len) = parsed.hash.map(|h| h.len()) else { return false };
    if !(SCRYPT_MIN_SALT..=SCRYPT_MAX_SALT).contains(&salt_len) || !(SCRYPT_MIN_DK..=SCRYPT_MAX_DK).contains(&dk_len) {
        return false;
    }
    Scrypt.verify_password(password, &parsed).is_ok()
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

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crypto_b64url_encode(s: u64) -> u64 {
    str_out(&URL_SAFE_NO_PAD.encode(&*utf8(s)))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crypto_b64url_decode(just: u64, nothing: u64, s: u64) -> u64 {
    let decoded = URL_SAFE_NO_PAD.decode(&*utf8(s)).ok().and_then(|b| String::from_utf8(b).ok());
    maybe_str(just, nothing, decoded)
}

fn str_result(res: Result<String, &'static str>) -> u64 {
    match res {
        Ok(s) => unsafe { str_out(&s) },
        Err(m) => throw(m),
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crypto_aes_key_from_hex(just: u64, nothing: u64, hex: u64) -> u64 {
    let cell = decode_hex_key(&text(hex)).ok().and_then(|mut raw| {
        let valid = UnboundKey::new(&AES_256_GCM, &raw).is_ok();
        let buf = valid.then(|| Own(new_buf(&[&raw])));
        zeroize_bytes(&mut raw);
        buf
    });
    maybe_val(just, nothing, cell)
}

crate::effect_fn!(rt_crypto_encrypt_aes_gcm, crypto_encrypt_aes_gcm_code(key, pt) {
    str_result(encrypt_aes_gcm(data(key), &utf8(pt)))
});

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crypto_decrypt_aes_gcm(just: u64, nothing: u64, key: u64, tok: u64) -> u64 {
    maybe_str(just, nothing, decrypt_aes_gcm(data(key), &text(tok)))
}

extern "C-unwind" fn cancel_crypto_code(f: u64, _: u64) -> u64 {
    unsafe {
        if let Some(tx) = CANCELERS.remove(&int_of(cap(f, 0))) {
            let _ = tx.send(());
        }
        UNIT
    }
}

unsafe fn spawn_blocking_aff<T: Send + 'static>(
    ok: u64,
    err: u64,
    work: impl FnOnce() -> Result<T, &'static str> + Send + 'static,
    encode: impl FnOnce(T) -> u64 + 'static,
) -> u64 {
    NEXT_CID += 1;
    let cid = NEXT_CID;
    let (ok, err) = (Own::share(ok), Own::share(err));
    let (tx, rx) = oneshot::channel::<()>();
    CANCELERS.insert(cid, tx);
    spawn(async move {
        let mut task = tokio::task::spawn_blocking(work);
        tokio::select! {
            res = &mut task => {
                CANCELERS.remove(&cid);
                match res {
                    Ok(Ok(v)) => {
                        let cell = Own(encode(v));
                        dec(rt_apply(rt_apply(ok.into_raw(), cell.into_raw()), UNIT));
                    }
                    Ok(Err(msg)) => {
                        let s = Own(str_out(msg));
                        dec(rt_apply(rt_apply(err.into_raw(), s.into_raw()), UNIT));
                    }
                    Err(_) => {
                        let s = Own(str_out("Pursc.Crypto: worker task failed"));
                        dec(rt_apply(rt_apply(err.into_raw(), s.into_raw()), UNIT));
                    }
                }
            }
            _ = rx => {}
        }
    });
    effect(cancel_crypto_code, &[imm(cid)])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crypto_hash_password(pw: u64, ok: u64, err: u64) -> u64 {
    effect(crypto_hash_password_code, &[pw, ok, err])
}

extern "C-unwind" fn crypto_hash_password_code(f: u64, _: u64) -> u64 {
    unsafe {
        let pw = utf8(cap(f, 0)).to_vec();
        spawn_blocking_aff(
            cap(f, 1),
            cap(f, 2),
            move || hash_password(&pw),
            |phc| str_out(&phc),
        )
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_crypto_verify_password(pw: u64, stored: u64, ok: u64, err: u64) -> u64 {
    effect(crypto_verify_password_code, &[pw, stored, ok, err])
}

extern "C-unwind" fn crypto_verify_password_code(f: u64, _: u64) -> u64 {
    unsafe {
        let pw = utf8(cap(f, 0)).to_vec();
        let stored = text(cap(f, 1));
        spawn_blocking_aff(
            cap(f, 2),
            cap(f, 3),
            move || Ok(verify_password(&pw, &stored)),
            |ok| if ok { TRUE } else { FALSE },
        )
    }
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
    str_result(uuid_named(&text(name), &text(ns), 3))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_uuid_v5(name: u64, ns: u64) -> u64 {
    str_result(uuid_named(&text(name), &text(ns), 5))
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

        let b64 = URL_SAFE_NO_PAD.encode(b"hello+world/=");
        assert_eq!(URL_SAFE_NO_PAD.decode(&b64).unwrap(), b"hello+world/=");
        let key = decode_hex_key("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f").unwrap();
        let tok = encrypt_aes_gcm(&key, b"top secret").unwrap();
        assert_eq!(decrypt_aes_gcm(&key, &tok).as_deref(), Some("top secret"));
        assert_eq!(decrypt_aes_gcm(&key, &format!("{tok}x")), None);
        assert!(decode_hex_key("short").is_err());

        let phc = hash_password_with(b"hunter2", 10, 8, 1).unwrap();
        assert!(phc.starts_with("$scrypt$ln=10,r=8,p=1$"));
        assert!(verify_password(b"hunter2", &phc));
        assert!(!verify_password(b"wrong", &phc));
        assert!(!verify_password(b"x", "$scrypt$ln=20,r=8,p=1$c29tZXNhbHRoaGVyZQ$c29tZWRla2hheWhlcmUxMjM0NTY3ODkwMTIzNDU2"));
        assert!(!verify_password(b"x", "$scrypt$ln=14,r=999,p=1$c29tZXNhbHRoaGVyZQ$c29tZWRla2hheWhlcmUxMjM0NTY3ODkwMTIzNDU2"));
        assert!(!verify_password(b"x", "$scrypt$ln=9,r=8,p=1$c29tZXNhbHRoaGVyZQ$c29tZWRla2hheWhlcmUxMjM0NTY3ODkwMTIzNDU2"));
        assert!(!verify_password(b"x", "$scrypt$ln=14,r=8,p=99$c29tZXNhbHRoaGVyZQ$c29tZWRla2hheWhlcmUxMjM0NTY3ODkwMTIzNDU2"));
        assert!(!verify_password(b"x", "$scrypt$ln=14$c29tZXNhbHRoaGVyZQ$c29tZWRla2hheWhlcmUxMjM0NTY3ODkwMTIzNDU2"));
        assert!(!verify_password(b"x", "$scrypt$ln=14,r=8,p=1$c2hvcnQ$c29tZWRla2hheWhlcmUxMjM0NTY3ODkwMTIzNDU2"));
    }
}
