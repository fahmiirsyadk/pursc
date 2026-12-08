//! `Pursc.Crypto` and `Data.UUID`: cryptographic hashes, HMAC, constant-time equality, Base64URL, AES-256-GCM, scrypt, CSPRNG, and RFC 4122 UUIDs.
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[
    rt("Pursc.Crypto.sha256", "rt_crypto_sha256", 1),
    rt("Pursc.Crypto.sha512", "rt_crypto_sha512", 1),
    rt("Pursc.Crypto.hmacSha256", "rt_crypto_hmac_sha256", 2),
    rt("Pursc.Crypto.timingSafeEqual", "rt_crypto_timing_safe_eq", 2),
    rt("Pursc.Crypto.base64UrlEncode", "rt_crypto_b64url_encode", 1),
    rt("Pursc.Crypto.base64UrlDecodeImpl", "rt_crypto_b64url_decode", 3),
    rt("Pursc.Crypto.aesKeyFromHexImpl", "rt_crypto_aes_key_from_hex", 3),
    rt("Pursc.Crypto.encryptAesGcm", "rt_crypto_encrypt_aes_gcm", 2),
    rt("Pursc.Crypto.decryptAesGcmImpl", "rt_crypto_decrypt_aes_gcm", 4),
    rt("Pursc.Crypto.hashPasswordFx", "rt_crypto_hash_password", 3),
    rt("Pursc.Crypto.verifyPasswordFx", "rt_crypto_verify_password", 4),
    rt("Pursc.Crypto.randomBytesHex", "rt_crypto_random_bytes_hex", 1),
    rt("Pursc.Crypto.randomUUID", "rt_uuid_v4", 0),
    rt("Data.UUID.getUUIDImpl", "rt_uuid_v4", 0),
    rt("Data.UUID.validateV4UUID", "rt_uuid_validate", 1),
    rt("Data.UUID.getUUID3Impl", "rt_uuid_v3", 2),
    rt("Data.UUID.getUUID5Impl", "rt_uuid_v5", 2),
];
