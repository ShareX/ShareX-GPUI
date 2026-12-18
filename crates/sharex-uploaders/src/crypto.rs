//! Shared hashing, HMAC-SHA1/SHA256, CSPRNG, and UTC timestamp helpers for signed cloud uploaders and OAuth.

use crate::sys;
use base64::Engine as _;
use sha1::{Digest as _, Sha1};
use sha2::{Sha256, Sha512};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn sha1_hex(data: &[u8]) -> String {
    hex_lower(&Sha1::digest(data))
}

/// [`sha1_hex`] of upload data, read as it is hashed.
pub fn sha1_hex_of(data: &crate::UploadData) -> std::io::Result<String> {
    let mut hasher = Sha1::new();
    data.for_each_block(|b| hasher.update(b))?;
    Ok(hex_lower(&hasher.finalize()))
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex_lower(&Sha256::digest(data))
}

/// [`sha256_hex`] of `len` bytes of upload data from `position`, read as they are hashed.
pub fn sha256_hex_of_range(data: &crate::UploadData, position: u64, len: u64) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    data.for_each_block_in(position, len, |b| hasher.update(b))?;
    Ok(hex_lower(&hasher.finalize()))
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// RFC 1321 MD5 digest (used by MediaFire request signatures and SendSpace login).
pub fn md5(data: &[u8]) -> [u8; 16] {
    md5::Md5::digest(data).into()
}

pub fn md5_hex(data: &[u8]) -> String {
    hex_lower(&md5(data))
}

/// RFC 4648 base64url without padding (used by OAuth 2.0 PKCE and MEGA).
pub fn base64url_encode(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Decodes RFC 4648 base64url with or without padding (`Mega.FromBase64URL`).
pub fn base64url_decode(value: &str) -> Result<Vec<u8>, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("Invalid base64url value.".into());
    }
    let normalized = trimmed.replace('-', "+").replace('_', "/");
    let unpadded = normalized.trim_end_matches('=');
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(unpadded)
        .map_err(|e| format!("Invalid base64url value: {e}"))
}

/// Constant-time byte slice equality (for MAC tags and OAuth `state` verification).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Generates `len` cryptographically secure random bytes from the OS CSPRNG.
pub fn random_bytes(len: usize) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    sys::os_random(&mut buf).expect("OS CSPRNG failed");
    buf
}

/// Generates a random RFC 4122 UUID v4 string (`xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx`) from the OS CSPRNG.
pub fn uuid_v4() -> String {
    let mut b = random_bytes(16);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// Generates `len` cryptographically secure ASCII alphanumeric characters (`[A-Za-z0-9]`).
pub fn random_alphanumeric(len: usize) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::with_capacity(len);
    // Rejection sampling avoids modulo bias across 62 characters (248 = 62 * 4).
    while out.len() < len {
        for b in random_bytes((len - out.len()).max(16)) {
            if b < 248 {
                out.push(ALPHABET[(b % 62) as usize] as char);
                if out.len() == len {
                    break;
                }
            }
        }
    }
    out
}

/// RFC 2104 HMAC over a hash function with `BLOCK`-byte blocks and `OUT`-byte digests.
fn hmac<const BLOCK: usize, const OUT: usize>(
    key: &[u8],
    data: &[u8],
    hash: impl Fn(&[&[u8]]) -> [u8; OUT],
) -> [u8; OUT] {
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let hashed = hash(&[key]);
        key_block[..OUT].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut o_pad = [0x5cu8; BLOCK];
    let mut i_pad = [0x36u8; BLOCK];
    for i in 0..BLOCK {
        o_pad[i] ^= key_block[i];
        i_pad[i] ^= key_block[i];
    }

    let inner_hash = hash(&[&i_pad, data]);
    hash(&[&o_pad, &inner_hash])
}

/// RFC 1320 MD4 digest (used by NTLMv2 `NTOWFv2` password hashing on Unix).
pub fn md4(data: &[u8]) -> [u8; 16] {
    let mut state = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_le_bytes());

    let (blocks, _) = padded.as_chunks::<64>();
    for block in blocks {
        let mut x = [0u32; 16];
        let (words, _) = block.as_chunks::<4>();
        for (i, &word) in words.iter().enumerate() {
            x[i] = u32::from_le_bytes(word);
        }
        let [mut a, mut b, mut c, mut d] = state;

        // Round 1
        for i in 0..4 {
            let k = i * 4;
            a = a.wrapping_add((b & c) | (!b & d)).wrapping_add(x[k]).rotate_left(3);
            d = d.wrapping_add((a & b) | (!a & c)).wrapping_add(x[k + 1]).rotate_left(7);
            c = c.wrapping_add((d & a) | (!d & b)).wrapping_add(x[k + 2]).rotate_left(11);
            b = b.wrapping_add((c & d) | (!c & a)).wrapping_add(x[k + 3]).rotate_left(19);
        }
        // Round 2
        for i in 0..4 {
            a = a.wrapping_add((b & c) | (b & d) | (c & d)).wrapping_add(x[i]).wrapping_add(0x5a82_7999).rotate_left(3);
            d = d.wrapping_add((a & b) | (a & c) | (b & c)).wrapping_add(x[i + 4]).wrapping_add(0x5a82_7999).rotate_left(5);
            c = c.wrapping_add((d & a) | (d & b) | (a & b)).wrapping_add(x[i + 8]).wrapping_add(0x5a82_7999).rotate_left(9);
            b = b.wrapping_add((c & d) | (c & a) | (d & a)).wrapping_add(x[i + 12]).wrapping_add(0x5a82_7999).rotate_left(13);
        }
        // Round 3
        for &i in &[0usize, 2, 1, 3] {
            a = a.wrapping_add(b ^ c ^ d).wrapping_add(x[i]).wrapping_add(0x6ed9_eba1).rotate_left(3);
            d = d.wrapping_add(a ^ b ^ c).wrapping_add(x[i + 8]).wrapping_add(0x6ed9_eba1).rotate_left(9);
            c = c.wrapping_add(d ^ a ^ b).wrapping_add(x[i + 4]).wrapping_add(0x6ed9_eba1).rotate_left(11);
            b = b.wrapping_add(c ^ d ^ a).wrapping_add(x[i + 12]).wrapping_add(0x6ed9_eba1).rotate_left(15);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }

    let mut out = [0u8; 16];
    for (i, w) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

/// RFC 2104 HMAC-MD5 using `md5::Md5` (used by NTLMv2 authentication on Unix).
pub fn hmac_md5(key: &[u8], data: &[u8]) -> [u8; 16] {
    hmac::<64, 16>(key, data, |chunks| {
        let mut h = md5::Md5::new();
        for chunk in chunks {
            h.update(chunk);
        }
        h.finalize().into()
    })
}

/// RFC 2104 HMAC-SHA1 using `sha1::Sha1` (used by OAuth 1.0a `HMAC-SHA1`).
pub fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; 20] {
    hmac::<64, 20>(key, data, |chunks| {
        let mut h = Sha1::new();
        for chunk in chunks {
            h.update(chunk);
        }
        h.finalize().into()
    })
}

/// RFC 2104 HMAC-SHA256 using `sha2::Sha256`.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    hmac::<64, 32>(key, data, |chunks| {
        let mut h = Sha256::new();
        for chunk in chunks {
            h.update(chunk);
        }
        h.finalize().into()
    })
}

const BASE58_ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Encodes `data` into Base58 (matching `ShareX.UploadersLib.Base58Converter.Encode`).
pub fn base58_encode(data: &[u8]) -> String {
    let leading_zeros = data.iter().take_while(|&&b| b == 0).count();
    let mut buf = data[leading_zeros..].to_vec();
    let mut digits = Vec::new();
    while !buf.is_empty() {
        let mut remainder = 0u32;
        let mut next = Vec::with_capacity(buf.len());
        for &b in &buf {
            let acc = (remainder << 8) | (b as u32);
            let q = acc / 58;
            remainder = acc % 58;
            if !next.is_empty() || q != 0 {
                next.push(q as u8);
            }
        }
        digits.push(BASE58_ALPHABET[remainder as usize] as char);
        buf = next;
    }
    let mut out = String::with_capacity(leading_zeros + digits.len());
    for _ in 0..leading_zeros {
        out.push('1');
    }
    for ch in digits.into_iter().rev() {
        out.push(ch);
    }
    out
}

/// Decodes a Base58 string back to raw bytes (matching `ShareX.UploadersLib.Base58Converter.Decode`).
pub fn base58_decode(data: &str) -> Result<Vec<u8>, String> {
    let leading_ones = data.bytes().take_while(|&b| b == b'1').count();
    let mut bytes: Vec<u8> = Vec::new();
    for (idx, b) in data.bytes().enumerate() {
        let val = BASE58_ALPHABET
            .iter()
            .position(|&c| c == b)
            .ok_or_else(|| format!("Invalid Base58 character '{}' at index {idx}.", b as char))? as u32;
        let mut carry = val;
        for out_b in bytes.iter_mut().rev() {
            let acc = (*out_b as u32) * 58 + carry;
            *out_b = (acc & 0xff) as u8;
            carry = acc >> 8;
        }
        while carry > 0 {
            bytes.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    let mut out = vec![0u8; leading_ones];
    out.extend_from_slice(&bytes);
    Ok(out)
}

/// Derives `dk_len` bytes with PBKDF2 (RFC 2898 / PKCS#5 v2.0) over the HMAC `prf`, whose output is `N` bytes.
fn pbkdf2<const N: usize>(prf: fn(&[u8], &[u8]) -> [u8; N], password: &[u8], salt: &[u8], iterations: u32, dk_len: usize) -> Vec<u8> {
    let iterations = iterations.max(1);
    let mut dk = Vec::with_capacity(dk_len);
    let mut block_idx = 1u32;
    while dk.len() < dk_len {
        let mut salt_block = Vec::with_capacity(salt.len() + 4);
        salt_block.extend_from_slice(salt);
        salt_block.extend_from_slice(&block_idx.to_be_bytes());
        let mut u = prf(password, &salt_block);
        let mut t = u;
        for _ in 1..iterations {
            u = prf(password, &u);
            for (dst, src) in t.iter_mut().zip(u.iter()) {
                *dst ^= *src;
            }
        }
        let need = (dk_len - dk.len()).min(N);
        dk.extend_from_slice(&t[..need]);
        block_idx = block_idx.wrapping_add(1);
    }
    dk
}

/// Derives `dk_len` bytes with PBKDF2-HMAC-SHA256 (RFC 2898 / PKCS#5 v2.0).
pub fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32, dk_len: usize) -> Vec<u8> {
    pbkdf2(hmac_sha256, password, salt, iterations, dk_len)
}

/// RFC 2104 HMAC-SHA512 using `sha2::Sha512`.
pub fn hmac_sha512(key: &[u8], data: &[u8]) -> [u8; 64] {
    hmac::<128, 64>(key, data, |chunks| {
        let mut h = Sha512::new();
        for chunk in chunks {
            h.update(chunk);
        }
        h.finalize().into()
    })
}

/// Derives `dk_len` bytes with PBKDF2-HMAC-SHA512 (RFC 2898 / PKCS#5 v2.0, used by MEGA v2 login).
pub fn pbkdf2_hmac_sha512(password: &[u8], salt: &[u8], iterations: u32, dk_len: usize) -> Vec<u8> {
    pbkdf2(hmac_sha512, password, salt, iterations, dk_len)
}

const AES_SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const AES_INV_SBOX: [u8; 256] = {
    let mut inv = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        inv[AES_SBOX[i] as usize] = i as u8;
        i += 1;
    }
    inv
};

const AES_RCON: [u8; 11] = [0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];

#[inline]
fn xtime(x: u8) -> u8 {
    (x << 1) ^ (if x & 0x80 != 0 { 0x1b } else { 0 })
}

#[inline]
fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if b & 1 != 0 {
            p ^= a;
        }
        a = xtime(a);
        b >>= 1;
    }
    p
}

fn aes256_key_expansion(key: &[u8; 32]) -> [[u8; 16]; 15] {
    let mut w = [[0u8; 4]; 60];
    let (key_words, _) = key.as_chunks::<4>();
    for (i, chunk) in key_words.iter().enumerate() {
        w[i] = *chunk;
    }
    for i in 8..60 {
        let mut temp = w[i - 1];
        if i % 8 == 0 {
            temp = [
                AES_SBOX[temp[1] as usize] ^ AES_RCON[i / 8],
                AES_SBOX[temp[2] as usize],
                AES_SBOX[temp[3] as usize],
                AES_SBOX[temp[0] as usize],
            ];
        } else if i % 8 == 4 {
            temp = [
                AES_SBOX[temp[0] as usize],
                AES_SBOX[temp[1] as usize],
                AES_SBOX[temp[2] as usize],
                AES_SBOX[temp[3] as usize],
            ];
        }
        for j in 0..4 {
            w[i][j] = w[i - 8][j] ^ temp[j];
        }
    }
    let mut round_keys = [[0u8; 16]; 15];
    for r in 0..15 {
        for c in 0..4 {
            round_keys[r][c * 4..c * 4 + 4].copy_from_slice(&w[r * 4 + c]);
        }
    }
    round_keys
}

fn aes256_encrypt_block(round_keys: &[[u8; 16]; 15], input: &[u8; 16]) -> [u8; 16] {
    let mut s = *input;
    for (dst, rk) in s.iter_mut().zip(round_keys[0].iter()) {
        *dst ^= *rk;
    }
    for (round, round_key) in round_keys.iter().enumerate().skip(1) {
        for b in &mut s {
            *b = AES_SBOX[*b as usize];
        }
        // ShiftRows (column-major 4x4 state)
        let t1 = s[1];
        s[1] = s[5];
        s[5] = s[9];
        s[9] = s[13];
        s[13] = t1;
        s.swap(2, 10);
        s.swap(6, 14);
        let t3 = s[15];
        s[15] = s[11];
        s[11] = s[7];
        s[7] = s[3];
        s[3] = t3;

        if round < 14 {
            let (cols, _) = s.as_chunks_mut::<4>();
            for col in cols {
                let (a0, a1, a2, a3) = (col[0], col[1], col[2], col[3]);
                let x0 = xtime(a0 ^ a1);
                let x1 = xtime(a1 ^ a2);
                let x2 = xtime(a2 ^ a3);
                let x3 = xtime(a3 ^ a0);
                let all = a0 ^ a1 ^ a2 ^ a3;
                col[0] ^= x0 ^ all;
                col[1] ^= x1 ^ all;
                col[2] ^= x2 ^ all;
                col[3] ^= x3 ^ all;
            }
        }
        for (dst, rk) in s.iter_mut().zip(round_key.iter()) {
            *dst ^= *rk;
        }
    }
    s
}

fn aes256_decrypt_block(round_keys: &[[u8; 16]; 15], input: &[u8; 16]) -> [u8; 16] {
    let mut s = *input;
    for (dst, rk) in s.iter_mut().zip(round_keys[14].iter()) {
        *dst ^= *rk;
    }
    for round in (0..14).rev() {
        // InvShiftRows
        let t1 = s[13];
        s[13] = s[9];
        s[9] = s[5];
        s[5] = s[1];
        s[1] = t1;
        s.swap(2, 10);
        s.swap(6, 14);
        let t3 = s[3];
        s[3] = s[7];
        s[7] = s[11];
        s[11] = s[15];
        s[15] = t3;

        for b in &mut s {
            *b = AES_INV_SBOX[*b as usize];
        }
        for (dst, rk) in s.iter_mut().zip(round_keys[round].iter()) {
            *dst ^= *rk;
        }
        if round > 0 {
            let (cols, _) = s.as_chunks_mut::<4>();
            for col in cols {
                let (s0, s1, s2, s3) = (col[0], col[1], col[2], col[3]);
                col[0] = gf_mul(s0, 0x0e) ^ gf_mul(s1, 0x0b) ^ gf_mul(s2, 0x0d) ^ gf_mul(s3, 0x09);
                col[1] = gf_mul(s0, 0x09) ^ gf_mul(s1, 0x0e) ^ gf_mul(s2, 0x0b) ^ gf_mul(s3, 0x0d);
                col[2] = gf_mul(s0, 0x0d) ^ gf_mul(s1, 0x09) ^ gf_mul(s2, 0x0e) ^ gf_mul(s3, 0x0b);
                col[3] = gf_mul(s0, 0x0b) ^ gf_mul(s1, 0x0d) ^ gf_mul(s2, 0x09) ^ gf_mul(s3, 0x0e);
            }
        }
    }
    s
}

/// Encrypts `plaintext` using AES-256-CBC with PKCS#7 padding.
pub fn aes256_cbc_encrypt(key: &[u8; 32], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    let round_keys = aes256_key_expansion(key);
    let pad_len = 16 - (plaintext.len() % 16);
    let mut padded = Vec::with_capacity(plaintext.len() + pad_len);
    padded.extend_from_slice(plaintext);
    padded.resize(plaintext.len() + pad_len, pad_len as u8);

    let mut out = Vec::with_capacity(padded.len());
    let mut prev = *iv;
    let (blocks, _) = padded.as_chunks::<16>();
    for chunk in blocks {
        let mut block = [0u8; 16];
        for i in 0..16 {
            block[i] = chunk[i] ^ prev[i];
        }
        prev = aes256_encrypt_block(&round_keys, &block);
        out.extend_from_slice(&prev);
    }
    out
}

/// Decrypts AES-256-CBC ciphertext with PKCS#7 unpadding.
pub fn aes256_cbc_decrypt(key: &[u8; 32], iv: &[u8; 16], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        return Err("Invalid AES-CBC ciphertext length.".into());
    }
    let round_keys = aes256_key_expansion(key);
    let mut out = Vec::with_capacity(ciphertext.len());
    let mut prev = *iv;
    let (blocks, _) = ciphertext.as_chunks::<16>();
    for &block in blocks {
        let dec = aes256_decrypt_block(&round_keys, &block);
        for i in 0..16 {
            out.push(dec[i] ^ prev[i]);
        }
        prev = block;
    }
    let pad = *out.last().unwrap_or(&0) as usize;
    if pad == 0 || pad > 16 || out.len() < pad || !out[out.len() - pad..].iter().all(|&b| b as usize == pad) {
        return Err("Invalid PKCS#7 padding.".into());
    }
    out.truncate(out.len() - pad);
    Ok(out)
}

fn aes128_key_expansion(key: &[u8; 16]) -> [[u8; 16]; 11] {
    let mut w = [[0u8; 4]; 44];
    let (key_words, _) = key.as_chunks::<4>();
    for (i, chunk) in key_words.iter().enumerate() {
        w[i] = *chunk;
    }
    for i in 4..44 {
        let mut temp = w[i - 1];
        if i % 4 == 0 {
            temp = [
                AES_SBOX[temp[1] as usize] ^ AES_RCON[i / 4],
                AES_SBOX[temp[2] as usize],
                AES_SBOX[temp[3] as usize],
                AES_SBOX[temp[0] as usize],
            ];
        }
        for j in 0..4 {
            w[i][j] = w[i - 4][j] ^ temp[j];
        }
    }
    let mut round_keys = [[0u8; 16]; 11];
    for r in 0..11 {
        for c in 0..4 {
            round_keys[r][c * 4..c * 4 + 4].copy_from_slice(&w[r * 4 + c]);
        }
    }
    round_keys
}

/// Encrypts a single 16-byte block with AES-128 (FIPS 197).
pub fn aes128_encrypt_block(key: &[u8; 16], input: &[u8; 16]) -> [u8; 16] {
    let round_keys = aes128_key_expansion(key);
    aes128_encrypt_block_expanded(&round_keys, input)
}

pub(crate) fn aes128_expand(key: &[u8; 16]) -> [[u8; 16]; 11] {
    aes128_key_expansion(key)
}

pub(crate) fn aes128_encrypt_block_expanded(round_keys: &[[u8; 16]; 11], input: &[u8; 16]) -> [u8; 16] {
    let mut s = *input;
    for (dst, rk) in s.iter_mut().zip(round_keys[0].iter()) {
        *dst ^= *rk;
    }
    for (round, round_key) in round_keys.iter().enumerate().skip(1) {
        for b in &mut s {
            *b = AES_SBOX[*b as usize];
        }
        let t1 = s[1];
        s[1] = s[5];
        s[5] = s[9];
        s[9] = s[13];
        s[13] = t1;
        s.swap(2, 10);
        s.swap(6, 14);
        let t3 = s[15];
        s[15] = s[11];
        s[11] = s[7];
        s[7] = s[3];
        s[3] = t3;

        if round < 10 {
            let (cols, _) = s.as_chunks_mut::<4>();
            for col in cols {
                let (a0, a1, a2, a3) = (col[0], col[1], col[2], col[3]);
                let x0 = xtime(a0 ^ a1);
                let x1 = xtime(a1 ^ a2);
                let x2 = xtime(a2 ^ a3);
                let x3 = xtime(a3 ^ a0);
                let all = a0 ^ a1 ^ a2 ^ a3;
                col[0] ^= x0 ^ all;
                col[1] ^= x1 ^ all;
                col[2] ^= x2 ^ all;
                col[3] ^= x3 ^ all;
            }
        }
        for (dst, rk) in s.iter_mut().zip(round_key.iter()) {
            *dst ^= *rk;
        }
    }
    s
}

/// Decrypts a single 16-byte block with AES-128 (FIPS 197).
pub fn aes128_decrypt_block(key: &[u8; 16], input: &[u8; 16]) -> [u8; 16] {
    let round_keys = aes128_key_expansion(key);
    aes128_decrypt_block_expanded(&round_keys, input)
}

pub(crate) fn aes128_decrypt_block_expanded(round_keys: &[[u8; 16]; 11], input: &[u8; 16]) -> [u8; 16] {
    let mut s = *input;
    for (dst, rk) in s.iter_mut().zip(round_keys[10].iter()) {
        *dst ^= *rk;
    }
    for round in (0..10).rev() {
        let t1 = s[13];
        s[13] = s[9];
        s[9] = s[5];
        s[5] = s[1];
        s[1] = t1;
        s.swap(2, 10);
        s.swap(6, 14);
        let t3 = s[3];
        s[3] = s[7];
        s[7] = s[11];
        s[11] = s[15];
        s[15] = t3;

        for b in &mut s {
            *b = AES_INV_SBOX[*b as usize];
        }
        for (dst, rk) in s.iter_mut().zip(round_keys[round].iter()) {
            *dst ^= *rk;
        }
        if round > 0 {
            let (cols, _) = s.as_chunks_mut::<4>();
            for col in cols {
                let (s0, s1, s2, s3) = (col[0], col[1], col[2], col[3]);
                col[0] = gf_mul(s0, 0x0e) ^ gf_mul(s1, 0x0b) ^ gf_mul(s2, 0x0d) ^ gf_mul(s3, 0x09);
                col[1] = gf_mul(s0, 0x09) ^ gf_mul(s1, 0x0e) ^ gf_mul(s2, 0x0b) ^ gf_mul(s3, 0x0d);
                col[2] = gf_mul(s0, 0x0d) ^ gf_mul(s1, 0x09) ^ gf_mul(s2, 0x0e) ^ gf_mul(s3, 0x0b);
                col[3] = gf_mul(s0, 0x0b) ^ gf_mul(s1, 0x0d) ^ gf_mul(s2, 0x09) ^ gf_mul(s3, 0x0e);
            }
        }
    }
    s
}

/// AES-128-ECB transform without padding (input must be a non-empty multiple of 16 bytes; used by MEGA).
pub fn aes128_ecb_transform(key: &[u8; 16], data: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
    if data.is_empty() || !data.len().is_multiple_of(16) {
        return Err("Invalid AES-128-ECB block length.".into());
    }
    let round_keys = aes128_key_expansion(key);
    let mut out = Vec::with_capacity(data.len());
    let (blocks, _) = data.as_chunks::<16>();
    for block in blocks {
        let transformed = if encrypt {
            aes128_encrypt_block_expanded(&round_keys, block)
        } else {
            aes128_decrypt_block_expanded(&round_keys, block)
        };
        out.extend_from_slice(&transformed);
    }
    Ok(out)
}

/// AES-128-CBC encryption without padding (input must be a multiple of 16 bytes; used by MEGA attributes).
pub fn aes128_cbc_encrypt_nopad(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>, String> {
    if data.is_empty() || !data.len().is_multiple_of(16) {
        return Err("Invalid AES-128-CBC block length.".into());
    }
    let round_keys = aes128_key_expansion(key);
    let mut out = Vec::with_capacity(data.len());
    let mut prev = *iv;
    let (blocks, _) = data.as_chunks::<16>();
    for chunk in blocks {
        let mut block = [0u8; 16];
        for i in 0..16 {
            block[i] = chunk[i] ^ prev[i];
        }
        prev = aes128_encrypt_block_expanded(&round_keys, &block);
        out.extend_from_slice(&prev);
    }
    Ok(out)
}

/// AES-128-CBC decryption without padding (input must be a multiple of 16 bytes; used by MEGA node names).
pub fn aes128_cbc_decrypt_nopad(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>, String> {
    if data.is_empty() || !data.len().is_multiple_of(16) {
        return Err("Invalid AES-128-CBC block length.".into());
    }
    let round_keys = aes128_key_expansion(key);
    let mut out = Vec::with_capacity(data.len());
    let mut prev = *iv;
    let (blocks, _) = data.as_chunks::<16>();
    for &block in blocks {
        let dec = aes128_decrypt_block_expanded(&round_keys, &block);
        for i in 0..16 {
            out.push(dec[i] ^ prev[i]);
        }
        prev = block;
    }
    Ok(out)
}

// ---- Unsigned arbitrary-precision integer arithmetic (for MEGA RSA session decryption) ----

#[derive(Clone, Debug, PartialEq, Eq)]
struct BigUint {
    /// Little-endian base-2^64 limbs, with no trailing zero limbs.
    limbs: Vec<u64>,
}

impl BigUint {
    fn from_be_bytes(bytes: &[u8]) -> Self {
        let mut limbs = Vec::with_capacity(bytes.len().div_ceil(8));
        let mut i = bytes.len();
        while i > 0 {
            let start = i.saturating_sub(8);
            let mut val = 0u64;
            for &b in &bytes[start..i] {
                val = (val << 8) | (b as u64);
            }
            limbs.push(val);
            i = start;
        }
        let mut n = Self { limbs };
        n.normalize();
        n
    }

    fn to_be_bytes(&self) -> Vec<u8> {
        if self.limbs.is_empty() {
            return vec![0];
        }
        let mut out = Vec::with_capacity(self.limbs.len() * 8);
        for &limb in self.limbs.iter().rev() {
            out.extend_from_slice(&limb.to_be_bytes());
        }
        let first_nz = out.iter().position(|&b| b != 0).unwrap_or(out.len() - 1);
        out[first_nz..].to_vec()
    }

    fn normalize(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn bit_len(&self) -> usize {
        match self.limbs.last() {
            None => 0,
            Some(&top) => (self.limbs.len() - 1) * 64 + (64 - top.leading_zeros() as usize),
        }
    }

    fn bit(&self, idx: usize) -> bool {
        let limb_idx = idx / 64;
        let bit_idx = idx % 64;
        limb_idx < self.limbs.len() && ((self.limbs[limb_idx] >> bit_idx) & 1) != 0
    }

    fn cmp_limbs(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
        if a.len() != b.len() {
            return a.len().cmp(&b.len());
        }
        for (&x, &y) in a.iter().rev().zip(b.iter().rev()) {
            if x != y {
                return x.cmp(&y);
            }
        }
        std::cmp::Ordering::Equal
    }

    fn shl_bits(&self, shift: usize) -> Self {
        if self.is_zero() || shift == 0 {
            return self.clone();
        }
        let word_shift = shift / 64;
        let bit_shift = shift % 64;
        let mut limbs = vec![0u64; word_shift + self.limbs.len() + 1];
        if bit_shift == 0 {
            limbs[word_shift..word_shift + self.limbs.len()].copy_from_slice(&self.limbs);
        } else {
            let mut carry = 0u64;
            for (i, &w) in self.limbs.iter().enumerate() {
                limbs[word_shift + i] = (w << bit_shift) | carry;
                carry = w >> (64 - bit_shift);
            }
            limbs[word_shift + self.limbs.len()] = carry;
        }
        let mut res = Self { limbs };
        res.normalize();
        res
    }

    fn shr1_assign(&mut self) {
        let mut carry = 0u64;
        for limb in self.limbs.iter_mut().rev() {
            let next_carry = *limb << 63;
            *limb = (*limb >> 1) | carry;
            carry = next_carry;
        }
        self.normalize();
    }

    fn sub_assign(&mut self, rhs: &Self) {
        let mut borrow = 0u128;
        for i in 0..self.limbs.len() {
            let a = self.limbs[i] as u128;
            let b = rhs.limbs.get(i).copied().unwrap_or(0) as u128 + borrow;
            if a >= b {
                self.limbs[i] = (a - b) as u64;
                borrow = 0;
            } else {
                self.limbs[i] = ((1u128 << 64) + a - b) as u64;
                borrow = 1;
            }
        }
        self.normalize();
    }

    fn mul(&self, rhs: &Self) -> Self {
        if self.is_zero() || rhs.is_zero() {
            return Self { limbs: Vec::new() };
        }
        let mut limbs = vec![0u64; self.limbs.len() + rhs.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u128;
            for (j, &b) in rhs.limbs.iter().enumerate() {
                let acc = (a as u128) * (b as u128) + (limbs[i + j] as u128) + carry;
                limbs[i + j] = acc as u64;
                carry = acc >> 64;
            }
            limbs[i + rhs.limbs.len()] = limbs[i + rhs.limbs.len()].wrapping_add(carry as u64);
        }
        let mut res = Self { limbs };
        res.normalize();
        res
    }

    fn rem(&self, modulus: &Self) -> Self {
        let mut r = self.clone();
        if Self::cmp_limbs(&r.limbs, &modulus.limbs) == std::cmp::Ordering::Less {
            return r;
        }
        let shift = r.bit_len() - modulus.bit_len();
        let mut d = modulus.shl_bits(shift);
        for _ in 0..=shift {
            if Self::cmp_limbs(&r.limbs, &d.limbs) != std::cmp::Ordering::Less {
                r.sub_assign(&d);
            }
            d.shr1_assign();
        }
        r
    }

    fn mod_pow(&self, exp: &Self, modulus: &Self) -> Self {
        let mut result = Self { limbs: vec![1] }.rem(modulus);
        let mut base = self.rem(modulus);
        let bits = exp.bit_len();
        for bit_idx in 0..bits {
            if exp.bit(bit_idx) {
                result = result.mul(&base).rem(modulus);
            }
            if bit_idx + 1 < bits {
                base = base.mul(&base).rem(modulus);
            }
        }
        result
    }
}

/// Computes `(base^exp) mod modulus` on unsigned big-endian byte slices (used by MEGA RSA session decryption).
pub fn mod_pow_be(base: &[u8], exp: &[u8], modulus: &[u8]) -> Result<Vec<u8>, String> {
    let m = BigUint::from_be_bytes(modulus);
    if m.is_zero() {
        return Err("Modulus cannot be zero.".into());
    }
    let b = BigUint::from_be_bytes(base);
    let e = BigUint::from_be_bytes(exp);
    Ok(b.mod_pow(&e, &m).to_be_bytes())
}

/// Computes `a * b` on unsigned big-endian byte slices (used to compute RSA modulus `p * q`).
pub fn mul_be(a: &[u8], b: &[u8]) -> Vec<u8> {
    BigUint::from_be_bytes(a).mul(&BigUint::from_be_bytes(b)).to_be_bytes()
}

/// Converts Unix seconds since 1970-01-01T00:00:00Z to `(year, month, day, hour, minute, second, weekday_sun0)` in UTC.
pub fn utc_parts(unix_secs: i64) -> (i32, u32, u32, u32, u32, u32, u32) {
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400) as u32;
    let weekday_sun0 = (days + 4).rem_euclid(7) as u32; // 1970-01-01 was Thursday (4).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m, d, secs_of_day / 3600, (secs_of_day % 3600) / 60, secs_of_day % 60, weekday_sun0)
}

pub fn unix_now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Formats a UTC timestamp as RFC 1123 (`"Thu, 01 Jan 1970 00:00:00 GMT"`), used by Azure Storage `x-ms-date`.
pub fn format_rfc1123(unix_secs: i64) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (y, m, d, h, mi, s, wd) = utc_parts(unix_secs);
    format!("{}, {d:02} {} {y:04} {h:02}:{mi:02}:{s:02} GMT", DAYS[wd as usize], MONTHS[(m - 1) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4231_hmac_sha256_vectors() {
        // Test Case 1
        assert_eq!(
            hex_lower(&hmac_sha256(&[0x0bu8; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        // Test Case 2
        assert_eq!(
            hex_lower(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // Test Case 6 (key > 64 bytes)
        assert_eq!(
            hex_lower(&hmac_sha256(&[0xaau8; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn rfc2202_hmac_sha1_vectors() {
        // Test Case 1
        assert_eq!(
            hex_lower(&hmac_sha1(&[0x0bu8; 20], b"Hi There")),
            "b617318655057264e28bc0b6fb378c8ef146be00"
        );
        // Test Case 2
        assert_eq!(
            hex_lower(&hmac_sha1(b"Jefe", b"what do ya want for nothing?")),
            "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
        );
        // Test Case 6 (key > 64 bytes)
        assert_eq!(
            hex_lower(&hmac_sha1(&[0xaau8; 80], b"Test Using Larger Than Block-Size Key - Hash Key First")),
            "aa4ae5e15272d00e95705637ce8a3b55ed402112"
        );
    }

    #[test]
    fn rfc1123_dates() {
        assert_eq!(format_rfc1123(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        // 2026-11-20T12:34:56Z is a Friday.
        assert_eq!(format_rfc1123(1_795_178_096), "Fri, 20 Nov 2026 12:34:56 GMT");
    }

    #[test]
    fn random_and_constant_time() {
        let a = random_alphanumeric(32);
        let b = random_alphanumeric(32);
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(a, b);
        assert!(constant_time_eq(b"hello", b"hello"));
        assert!(!constant_time_eq(b"hello", b"hellp"));
        assert!(!constant_time_eq(b"hello", b"hell"));
    }

    #[test]
    fn base58_roundtrip_and_leading_zeros() {
        assert_eq!(base58_encode(&[]), "");
        assert_eq!(base58_encode(&[0, 0, 1]), "112");
        assert_eq!(base58_encode(b"Hello World!"), "2NEpo7TZRRrLZSi2U");
        assert_eq!(base58_decode("2NEpo7TZRRrLZSi2U").unwrap(), b"Hello World!");
        assert_eq!(base58_decode("112").unwrap(), vec![0, 0, 1]);
        assert!(base58_decode("0OIl").is_err());
    }

    #[test]
    fn pbkdf2_sha256_rfc_vectors() {
        // Test vectors derived from RFC 7914 / Python hashlib.pbkdf2_hmac('sha256', ...)
        assert_eq!(
            hex_lower(&pbkdf2_hmac_sha256(b"password", b"salt", 1, 32)),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
        assert_eq!(
            hex_lower(&pbkdf2_hmac_sha256(b"password", b"salt", 2, 32)),
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
        );
        assert_eq!(
            hex_lower(&pbkdf2_hmac_sha256(b"password", b"salt", 4096, 32)),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
        );
    }

    #[test]
    fn aes256_cbc_nist_sp800_38a_and_pkcs7_roundtrip() {
        // NIST SP 800-38A F.2.5 CBC-AES256 first block vector
        let key: [u8; 32] = [
            0x60, 0x3d, 0xeb, 0x10, 0x15, 0xca, 0x71, 0xbe,
            0x2b, 0x73, 0xae, 0xf0, 0x85, 0x7d, 0x77, 0x81,
            0x1f, 0x35, 0x2c, 0x07, 0x3b, 0x61, 0x08, 0xd7,
            0x2d, 0x98, 0x10, 0xa3, 0x09, 0x14, 0xdf, 0xf4,
        ];
        let iv: [u8; 16] = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
            0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
        ];
        let pt: [u8; 16] = [
            0x6b, 0xc1, 0xbe, 0xe2, 0x2e, 0x40, 0x9f, 0x96,
            0xe9, 0x3d, 0x7e, 0x11, 0x73, 0x93, 0x17, 0x2a,
        ];
        let ct = aes256_cbc_encrypt(&key, &iv, &pt);
        assert_eq!(ct.len(), 32); // 16-byte plaintext + 16-byte PKCS#7 padding block
        assert_eq!(hex_lower(&ct[..16]), "f58c4c04d6e5f1ba779eabfb5f7bfbd6");
        assert_eq!(aes256_cbc_decrypt(&key, &iv, &ct).unwrap(), pt);

        // Multi-block unaligned payload roundtrip
        let msg = br#"{"paste":"Hello PrivateBin v2 encryption!"}"#;
        let enc = aes256_cbc_encrypt(&key, &iv, msg);
        assert_eq!(aes256_cbc_decrypt(&key, &iv, &enc).unwrap(), msg);
    }

    #[test]
    fn rfc1320_md4_vectors() {
        assert_eq!(hex_lower(&md4(b"")), "31d6cfe0d16ae931b73c59d7e0c089c0");
        assert_eq!(hex_lower(&md4(b"a")), "bde52cb31de33e46245e05fbdbd6fb24");
        assert_eq!(hex_lower(&md4(b"abc")), "a448017aaf21d8525fc10ae87aa6729d");
        assert_eq!(hex_lower(&md4(b"message digest")), "d9130a8164549fe818874806e1c7014b");
        assert_eq!(hex_lower(&md4(b"abcdefghijklmnopqrstuvwxyz")), "d79e1c308aa5bbcdeea8ed63df412da9");
        assert_eq!(
            hex_lower(&md4(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789")),
            "043f8582f241db351ce627e153e7f0e4"
        );
        assert_eq!(
            hex_lower(&md4(b"12345678901234567890123456789012345678901234567890123456789012345678901234567890")),
            "e33b4ddc9c38f2199c3e7b164fcc0536"
        );
    }

    #[test]
    fn rfc2202_hmac_md5_vectors() {
        assert_eq!(hex_lower(&hmac_md5(&[0x0bu8; 16], b"Hi There")), "9294727a3638bb1c13f48ef8158bfc9d");
        assert_eq!(hex_lower(&hmac_md5(b"Jefe", b"what do ya want for nothing?")), "750c783e6ab0b503eaa86e310a5db738");
        assert_eq!(
            hex_lower(&hmac_md5(&[0xaau8; 80], b"Test Using Larger Than Block-Size Key - Hash Key First")),
            "6b1ab7fe4bd7bf8f0b62e6ce61b9d0cd"
        );
    }

    #[test]
    fn rfc1321_md5_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5_hex(b"message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(md5_hex(b"abcdefghijklmnopqrstuvwxyz"), "c3fcd3d76192e4007dfb496cca67e13b");
    }

    #[test]
    fn rfc4231_hmac_sha512_and_pbkdf2_sha512() {
        // RFC 4231 Test Case 1
        assert_eq!(
            hex_lower(&hmac_sha512(&[0x0bu8; 20], b"Hi There")),
            "87aa7cdea5ef619d4ff0b4241a1d6cb02379f4e2ce4ec2787ad0b30545e17cdedaa833b7d6b8a702038b274eaea3f4e4be9d914eeb61f1702e696c203a126854"
        );
        // RFC 4231 Test Case 6: a key longer than SHA-512's 128-byte block is hashed first.
        assert_eq!(
            hex_lower(&hmac_sha512(&[0xaau8; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")),
            "80b24263c7c1a3ebb71493c1dd7be8b49b46d1f41b4aeec1121b013783f8f3526b56d037e05f2598bd0fd2215d6a1e5295e64f73f63f0aec8b915a985d786598"
        );
        // PBKDF2-HMAC-SHA512 vector ("password", "salt", 1, 32)
        assert_eq!(
            hex_lower(&pbkdf2_hmac_sha512(b"password", b"salt", 1, 32)),
            "867f70cf1ade02cff3752599a3a53dc4af34c7a669815ae5d513554e1c8cf252"
        );
    }

    #[test]
    fn fips197_aes128_vectors() {
        let key: [u8; 16] = [
            0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6,
            0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c,
        ];
        let pt: [u8; 16] = [
            0x32, 0x43, 0xf6, 0xa8, 0x88, 0x5a, 0x30, 0x8d,
            0x31, 0x31, 0x98, 0xa2, 0xe0, 0x37, 0x07, 0x34,
        ];
        let ct = aes128_encrypt_block(&key, &pt);
        assert_eq!(hex_lower(&ct), "3925841d02dc09fbdc118597196a0b32");
        assert_eq!(aes128_decrypt_block(&key, &ct), pt);

        let ecb = aes128_ecb_transform(&key, &pt, true).unwrap();
        assert_eq!(ecb, ct);
        assert_eq!(aes128_ecb_transform(&key, &ecb, false).unwrap(), pt);

        let iv = [0u8; 16];
        let cbc = aes128_cbc_encrypt_nopad(&key, &iv, &pt).unwrap();
        assert_eq!(cbc, ct);
        assert_eq!(aes128_cbc_decrypt_nopad(&key, &iv, &cbc).unwrap(), pt);
    }

    #[test]
    fn biguint_rsa_mod_pow_roundtrip() {
        // Classic textbook RSA: p = 61, q = 53 -> n = 3233, e = 17, d = 2753
        let p = [61u8];
        let q = [53u8];
        let n = mul_be(&p, &q);
        assert_eq!(n, [0x0c, 0xa1]); // 3233
        let msg = [65u8];
        let enc = mod_pow_be(&msg, &[17], &n).unwrap();
        assert_eq!(enc, [0x0a, 0xe6]); // 2790
        let dec = mod_pow_be(&enc, &[0x0a, 0xc1], &n).unwrap(); // 2753
        assert_eq!(dec, [65]);

        // Larger 128-bit primes test
        let a = [0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x11, 0x22, 0x33, 0x44];
        let b = [0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10];
        let m = [0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01, 0x23, 0x45, 0x67, 0x89];
        let res = mod_pow_be(&a, &[3], &m).unwrap();
        let expected = BigUint::from_be_bytes(&a).mul(&BigUint::from_be_bytes(&a)).mul(&BigUint::from_be_bytes(&a)).rem(&BigUint::from_be_bytes(&m)).to_be_bytes();
        assert_eq!(res, expected);
        assert!(!mul_be(&a, &b).is_empty());
    }

    #[test]
    fn os_csprng_fills_empty_small_and_multi_page_buffers() {
        assert!(random_bytes(0).is_empty());
        let a = random_bytes(32);
        let b = random_bytes(32);
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert!(a.iter().any(|&x| x != 0));

        let large = random_bytes(1024);
        assert_eq!(large.len(), 1024);
        assert!(large.iter().any(|&x| x != 0));
    }
}
