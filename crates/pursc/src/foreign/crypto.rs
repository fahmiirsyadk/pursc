//! `Pursc.Crypto` and `Data.UUID`: digests, HMAC, constant-time equality, CSPRNG, and UUIDs in pursrt-ext's `crypto.rs`.
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[
    rt("Pursc.Crypto.sha256", "rt_crypto_sha256", 1),
    rt("Pursc.Crypto.sha512", "rt_crypto_sha512", 1),
    rt("Pursc.Crypto.hmacSha256", "rt_crypto_hmac_sha256", 2),
    rt("Pursc.Crypto.timingSafeEqual", "rt_crypto_timing_safe_eq", 2),
    rt("Pursc.Crypto.randomBytesHex", "rt_crypto_random_bytes_hex", 1),
    rt("Pursc.Crypto.randomUUID", "rt_uuid_v4", 0),
    rt("Data.UUID.getUUIDImpl", "rt_uuid_v4", 0),
    rt("Data.UUID.validateV4UUID", "rt_uuid_validate", 1),
    rt("Data.UUID.getUUID3Impl", "rt_uuid_v3", 2),
    rt("Data.UUID.getUUID5Impl", "rt_uuid_v5", 2),
];
