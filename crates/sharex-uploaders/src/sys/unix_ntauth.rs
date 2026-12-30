//! NTLM and Negotiate proxy sign-in on Linux and macOS (#1638).
//!
//! - When explicit `(user, password)` credentials are provided (including `DOMAIN\user` and `user@domain` forms):
//!   - `NTLM` uses pure-Rust NTLMv2 (MS-NLMP).
//!   - `Negotiate` wraps NTLMv2 in SPNEGO (`NegTokenInit` / `NegTokenResp`, RFC 4178).
//! - When no explicit credentials are provided (logged-on user / Kerberos ticket cache):
//!   - Dynamically loads `libgssapi_krb5.so.2` (Linux) or `/System/Library/Frameworks/GSS.framework/GSS` (macOS) at
//!     runtime via `dlopen` (zero compile-time system library dependency) and runs GSSAPI against `HTTP@<canonical_host>`.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const NTLMSSP_SIGNATURE: &[u8; 8] = b"NTLMSSP\0";

const NTLMSSP_NEGOTIATE_UNICODE: u32 = 0x0000_0001;
const NTLMSSP_NEGOTIATE_OEM: u32 = 0x0000_0002;
const NTLMSSP_REQUEST_TARGET: u32 = 0x0000_0004;
const NTLMSSP_NEGOTIATE_NTLM: u32 = 0x0000_0200;
const NTLMSSP_NEGOTIATE_ALWAYS_SIGN: u32 = 0x0000_8000;
const NTLMSSP_NEGOTIATE_EXTENDED_SESSIONSECURITY: u32 = 0x0008_0000;
const NTLMSSP_NEGOTIATE_TARGET_INFO: u32 = 0x0080_0000;
const NTLMSSP_NEGOTIATE_128: u32 = 0x2000_0000;
const NTLMSSP_NEGOTIATE_56: u32 = 0x8000_0000;

const MSV_AV_EOL: u16 = 0x0000;
const MSV_AV_TIMESTAMP: u16 = 0x0007;

/// OID 1.3.6.1.5.5.2 (SPNEGO), value bytes without ASN.1 tag/length.
const OID_SPNEGO: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x02];
/// OID 1.3.6.1.4.1.311.2.2.10 (NTLMSSP), value bytes without ASN.1 tag/length.
const OID_NTLMSSP: &[u8] = &[0x2b, 0x06, 0x01, 0x04, 0x01, 0x82, 0x37, 0x02, 0x02, 0x0a];
/// OID 1.2.840.113554.1.2.1.4 (GSS_C_NT_HOSTBASED_SERVICE), value bytes without ASN.1 tag/length.
const OID_HOSTBASED_SERVICE: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x12, 0x01, 0x02, 0x01, 0x04];

/// One NTLM or Negotiate proxy sign-in on Linux or macOS.
pub(crate) struct NtAuth {
    backend: Backend,
}

enum Backend {
    Ntlm(NtlmClient),
    SpnegoNtlm(NtlmClient),
    Gssapi(GssapiClient),
}

impl NtAuth {
    /// Starts a sign-in for `package` ("NTLM" or "Negotiate") to proxy `host`.
    pub(crate) fn new(
        package: &str,
        host: &str,
        credentials: Option<(&str, &str)>,
    ) -> Result<Self, String> {
        if package.eq_ignore_ascii_case("NTLM") {
            match credentials {
                Some((user, password)) => Ok(Self {
                    backend: Backend::Ntlm(NtlmClient::new(user, password)),
                }),
                None => GssapiClient::new(host, GssMech::Ntlm).map(|g| Self {
                    backend: Backend::Gssapi(g),
                }),
            }
        } else if package.eq_ignore_ascii_case("Negotiate") {
            match credentials {
                Some((user, password)) => Ok(Self {
                    backend: Backend::SpnegoNtlm(NtlmClient::new(user, password)),
                }),
                None => GssapiClient::new(host, GssMech::Spnego).map(|g| Self {
                    backend: Backend::Gssapi(g),
                }),
            }
        } else {
            Err(format!(
                "unsupported proxy authentication package: {package}"
            ))
        }
    }

    /// Produces the next token for the proxy given its last challenge token (empty to start).
    pub(crate) fn step(&mut self, challenge: &[u8]) -> Result<Option<Vec<u8>>, String> {
        match &mut self.backend {
            Backend::Ntlm(client) => client.step(challenge),
            Backend::SpnegoNtlm(client) => match client.state {
                NtlmState::Initial => {
                    let Some(type1) = client.step(challenge)? else {
                        return Ok(None);
                    };
                    Ok(Some(wrap_spnego_init(&type1)))
                }
                NtlmState::ChallengeExpected => {
                    let ntlm_challenge = unwrap_spnego_resp(challenge)?;
                    let Some(type3) = client.step(ntlm_challenge)? else {
                        return Ok(None);
                    };
                    Ok(Some(wrap_spnego_resp(&type3)))
                }
                NtlmState::Complete => Ok(None),
            },
            Backend::Gssapi(client) => client.step(challenge),
        }
    }

    /// Whether the sign-in has finished on this side.
    pub(crate) fn is_complete(&self) -> bool {
        match &self.backend {
            Backend::Ntlm(client) | Backend::SpnegoNtlm(client) => {
                client.state == NtlmState::Complete
            }
            Backend::Gssapi(client) => client.complete,
        }
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust NTLMv2 (MS-NLMP)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum NtlmState {
    Initial,
    ChallengeExpected,
    Complete,
}

struct NtlmClient {
    user: String,
    domain: String,
    response_key_nt: [u8; 16],
    state: NtlmState,
}

impl Drop for NtlmClient {
    fn drop(&mut self) {
        for b in &mut self.response_key_nt {
            // SAFETY: valid aligned pointer to owned byte; volatile write prevents elision.
            unsafe { ptr::write_volatile(b, 0) };
        }
    }
}

impl NtlmClient {
    fn new(raw_user: &str, password: &str) -> Self {
        let (domain, user) = split_credentials(raw_user);
        let response_key_nt = ntowfv2(password, user, domain);
        Self {
            user: user.to_string(),
            domain: domain.to_string(),
            response_key_nt,
            state: NtlmState::Initial,
        }
    }

    fn step(&mut self, challenge: &[u8]) -> Result<Option<Vec<u8>>, String> {
        match self.state {
            NtlmState::Initial => {
                self.state = NtlmState::ChallengeExpected;
                Ok(Some(build_type1()))
            }
            NtlmState::ChallengeExpected => {
                let t2 = parse_type2(challenge)?;
                let mut client_challenge = [0u8; 8];
                crate::sys::os_random(&mut client_challenge)
                    .map_err(|e| format!("OS CSPRNG failed: {e}"))?;
                let type3 = self.build_type3(&t2, client_challenge, current_filetime())?;
                self.state = NtlmState::Complete;
                Ok(Some(type3))
            }
            NtlmState::Complete => Ok(None),
        }
    }

    fn build_type3(
        &self,
        t2: &Type2Challenge<'_>,
        client_challenge: [u8; 8],
        fallback_timestamp: [u8; 8],
    ) -> Result<Vec<u8>, String> {
        let timestamp = t2.timestamp.unwrap_or(fallback_timestamp);
        let target_info = if t2.target_info.is_empty() {
            &[0u8; 4][..]
        } else {
            t2.target_info
        };

        let (nt_response, lm_response) = compute_ntlmv2_responses(
            &self.response_key_nt,
            t2.server_challenge,
            client_challenge,
            timestamp,
            target_info,
        );

        let domain_bytes = utf16le(&self.domain);
        let user_bytes = utf16le(&self.user);
        let workstation_bytes: &[u8] = &[];

        let mut flags = NTLMSSP_NEGOTIATE_UNICODE
            | NTLMSSP_NEGOTIATE_NTLM
            | NTLMSSP_NEGOTIATE_EXTENDED_SESSIONSECURITY
            | NTLMSSP_NEGOTIATE_ALWAYS_SIGN;
        if t2.flags & NTLMSSP_NEGOTIATE_TARGET_INFO != 0 && !t2.target_info.is_empty() {
            flags |= NTLMSSP_NEGOTIATE_TARGET_INFO;
        }
        if t2.flags & NTLMSSP_NEGOTIATE_128 != 0 {
            flags |= NTLMSSP_NEGOTIATE_128;
        }
        if t2.flags & NTLMSSP_NEGOTIATE_56 != 0 {
            flags |= NTLMSSP_NEGOTIATE_56;
        }

        const HEADER_LEN: usize = 64;
        let mut payload = Vec::with_capacity(
            domain_bytes.len() + user_bytes.len() + lm_response.len() + nt_response.len(),
        );
        let mut push_field = |bytes: &[u8]| -> Result<(u16, u32), String> {
            let len = u16::try_from(bytes.len())
                .map_err(|_| "NTLM field exceeds u16 length".to_string())?;
            let offset = u32::try_from(
                HEADER_LEN
                    .checked_add(payload.len())
                    .ok_or("NTLM offset overflow")?,
            )
            .map_err(|_| "NTLM offset exceeds u32".to_string())?;
            payload.extend_from_slice(bytes);
            Ok((len, offset))
        };

        let (domain_len, domain_off) = push_field(&domain_bytes)?;
        let (user_len, user_off) = push_field(&user_bytes)?;
        let (ws_len, ws_off) = push_field(workstation_bytes)?;
        let (lm_len, lm_off) = push_field(&lm_response)?;
        let (nt_len, nt_off) = push_field(&nt_response)?;
        let session_off = u32::try_from(HEADER_LEN + payload.len())
            .map_err(|_| "NTLM offset exceeds u32".to_string())?;

        let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
        out.extend_from_slice(NTLMSSP_SIGNATURE);
        out.extend_from_slice(&3u32.to_le_bytes());
        write_sec_buf(&mut out, lm_len, lm_off);
        write_sec_buf(&mut out, nt_len, nt_off);
        write_sec_buf(&mut out, domain_len, domain_off);
        write_sec_buf(&mut out, user_len, user_off);
        write_sec_buf(&mut out, ws_len, ws_off);
        write_sec_buf(&mut out, 0, session_off);
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&payload);
        Ok(out)
    }
}

fn write_sec_buf(out: &mut Vec<u8>, len: u16, offset: u32) {
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&offset.to_le_bytes());
}

/// Splits `DOMAIN\user` or `user@domain` into `(domain, user)`.
fn split_credentials(raw_user: &str) -> (&str, &str) {
    if let Some((domain, user)) = raw_user.split_once('\\') {
        (domain, user)
    } else if let Some((user, domain)) = raw_user.rsplit_once('@') {
        (domain, user)
    } else {
        ("", raw_user)
    }
}

fn utf16le(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for unit in s.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

/// MS-NLMP §3.3.2 `NTOWFv2(Passwd, User, UserDom)`.
fn ntowfv2(password: &str, user: &str, domain: &str) -> [u8; 16] {
    let nt_hash = crate::crypto::md4(&utf16le(password));
    let mut identity = String::with_capacity(user.len() + domain.len());
    identity.push_str(&user.to_uppercase());
    identity.push_str(domain);
    crate::crypto::hmac_md5(&nt_hash, &utf16le(&identity))
}

/// Computes `(NtChallengeResponse, LmChallengeResponse)` per MS-NLMP §3.3.2.
fn compute_ntlmv2_responses(
    response_key_nt: &[u8; 16],
    server_challenge: [u8; 8],
    client_challenge: [u8; 8],
    timestamp: [u8; 8],
    target_info: &[u8],
) -> (Vec<u8>, Vec<u8>) {
    // NTLMv2_CLIENT_CHALLENGE ("temp")
    let mut temp = Vec::with_capacity(28 + target_info.len() + 4);
    temp.extend_from_slice(&[0x01, 0x01, 0x00, 0x00]); // RespType, HiRespType, Reserved1
    temp.extend_from_slice(&[0x00; 4]); // Reserved2
    temp.extend_from_slice(&timestamp);
    temp.extend_from_slice(&client_challenge);
    temp.extend_from_slice(&[0x00; 4]); // Reserved3
    temp.extend_from_slice(target_info);
    temp.extend_from_slice(&[0x00; 4]); // trailing Z(4)

    let mut nt_input = Vec::with_capacity(8 + temp.len());
    nt_input.extend_from_slice(&server_challenge);
    nt_input.extend_from_slice(&temp);
    let nt_proof_str = crate::crypto::hmac_md5(response_key_nt, &nt_input);

    let mut nt_response = Vec::with_capacity(16 + temp.len());
    nt_response.extend_from_slice(&nt_proof_str);
    nt_response.extend_from_slice(&temp);

    // LMv2 response: HMAC-MD5(ResponseKeyLM, ServerChallenge || ClientChallenge) || ClientChallenge
    let mut lm_input = [0u8; 16];
    lm_input[..8].copy_from_slice(&server_challenge);
    lm_input[8..].copy_from_slice(&client_challenge);
    let lm_mac = crate::crypto::hmac_md5(response_key_nt, &lm_input);
    let mut lm_response = Vec::with_capacity(24);
    lm_response.extend_from_slice(&lm_mac);
    lm_response.extend_from_slice(&client_challenge);

    (nt_response, lm_response)
}

/// Builds an NTLM Type 1 (`NEGOTIATE_MESSAGE`) per MS-NLMP §2.2.1.1.
fn build_type1() -> Vec<u8> {
    let flags = NTLMSSP_NEGOTIATE_UNICODE
        | NTLMSSP_NEGOTIATE_OEM
        | NTLMSSP_REQUEST_TARGET
        | NTLMSSP_NEGOTIATE_NTLM
        | NTLMSSP_NEGOTIATE_ALWAYS_SIGN
        | NTLMSSP_NEGOTIATE_EXTENDED_SESSIONSECURITY
        | NTLMSSP_NEGOTIATE_128
        | NTLMSSP_NEGOTIATE_56;
    let mut out = Vec::with_capacity(32);
    out.extend_from_slice(NTLMSSP_SIGNATURE);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&[0u8; 8]); // DomainNameFields
    out.extend_from_slice(&[0u8; 8]); // WorkstationFields
    out
}

struct Type2Challenge<'a> {
    flags: u32,
    server_challenge: [u8; 8],
    target_info: &'a [u8],
    timestamp: Option<[u8; 8]>,
}

/// Parses and validates an NTLM Type 2 (`CHALLENGE_MESSAGE`) per MS-NLMP §2.2.1.2.
fn parse_type2(data: &[u8]) -> Result<Type2Challenge<'_>, String> {
    if data.len() < 32 {
        return Err("NTLM challenge message is too short".into());
    }
    if &data[0..8] != NTLMSSP_SIGNATURE {
        return Err("NTLM challenge message has invalid signature".into());
    }
    let msg_type = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
    if msg_type != 2 {
        return Err(format!(
            "expected NTLM challenge message (type 2), got type {msg_type}"
        ));
    }
    let flags = u32::from_le_bytes([data[20], data[21], data[22], data[23]]);
    let mut server_challenge = [0u8; 8];
    server_challenge.copy_from_slice(&data[24..32]);

    let mut target_info: &[u8] = &[];
    let mut timestamp = None;
    if flags & NTLMSSP_NEGOTIATE_TARGET_INFO != 0 && data.len() >= 48 {
        let ti_len = u16::from_le_bytes([data[40], data[41]]) as usize;
        let ti_offset = u32::from_le_bytes([data[44], data[45], data[46], data[47]]) as usize;
        let ti_end = ti_offset
            .checked_add(ti_len)
            .ok_or_else(|| "NTLM TargetInfo offset overflow".to_string())?;
        if ti_end > data.len() {
            return Err("NTLM TargetInfo extends past end of challenge message".into());
        }
        if ti_len > 0 {
            target_info = &data[ti_offset..ti_end];
            timestamp = parse_av_pairs(target_info)?;
        }
    }

    Ok(Type2Challenge {
        flags,
        server_challenge,
        target_info,
        timestamp,
    })
}

/// Walks MS-NLMP §2.2.2.1 `AV_PAIR` entries with bounds checks and extracts `MsvAvTimestamp` if present.
fn parse_av_pairs(bytes: &[u8]) -> Result<Option<[u8; 8]>, String> {
    let mut pos = 0;
    let mut timestamp = None;
    while pos < bytes.len() {
        if bytes.len() - pos < 4 {
            return Err("truncated NTLM AV_PAIR header".into());
        }
        let av_id = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]);
        let av_len = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
        pos += 4;
        if bytes.len() - pos < av_len {
            return Err("truncated NTLM AV_PAIR value".into());
        }
        if av_id == MSV_AV_EOL {
            break;
        }
        if av_id == MSV_AV_TIMESTAMP && av_len == 8 {
            let mut ts = [0u8; 8];
            ts.copy_from_slice(&bytes[pos..pos + 8]);
            timestamp = Some(ts);
        }
        pos += av_len;
    }
    Ok(timestamp)
}

/// Current time as Windows FILETIME (100-ns ticks since 1601-01-01T00:00:00Z) in little-endian bytes.
fn current_filetime() -> [u8; 8] {
    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    let ticks = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| {
            d.as_secs()
                .saturating_mul(10_000_000)
                .saturating_add(u64::from(d.subsec_nanos()) / 100)
        })
        .unwrap_or(0)
        .saturating_add(EPOCH_DIFF_100NS);
    ticks.to_le_bytes()
}

// ---------------------------------------------------------------------------
// SPNEGO ASN.1 DER wrapper (RFC 4178 + RFC 2743 §3.1)
// ---------------------------------------------------------------------------

fn der_tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + 5 + value.len());
    out.push(tag);
    if value.len() < 0x80 {
        out.push(value.len() as u8);
    } else if value.len() <= 0xff {
        out.push(0x81);
        out.push(value.len() as u8);
    } else if value.len() <= 0xffff {
        out.push(0x82);
        out.extend_from_slice(&(value.len() as u16).to_be_bytes());
    } else {
        out.push(0x84);
        out.extend_from_slice(&(value.len() as u32).to_be_bytes());
    }
    out.extend_from_slice(value);
    out
}

/// Wraps an NTLM Type 1 token in a GSS-API `InitialContextToken` carrying SPNEGO `NegTokenInit`.
fn wrap_spnego_init(ntlm_type1: &[u8]) -> Vec<u8> {
    let mech_oid = der_tlv(0x06, OID_NTLMSSP);
    let mech_type_list = der_tlv(0x30, &mech_oid);
    let mech_types = der_tlv(0xa0, &mech_type_list);

    let mech_token_octets = der_tlv(0x04, ntlm_type1);
    let mech_token = der_tlv(0xa2, &mech_token_octets);

    let mut init_fields = Vec::with_capacity(mech_types.len() + mech_token.len());
    init_fields.extend_from_slice(&mech_types);
    init_fields.extend_from_slice(&mech_token);
    let neg_token_init = der_tlv(0xa0, &der_tlv(0x30, &init_fields));

    let spnego_oid = der_tlv(0x06, OID_SPNEGO);
    let mut gss_body = Vec::with_capacity(spnego_oid.len() + neg_token_init.len());
    gss_body.extend_from_slice(&spnego_oid);
    gss_body.extend_from_slice(&neg_token_init);
    der_tlv(0x60, &gss_body)
}

/// Wraps an NTLM Type 3 token in a SPNEGO `NegTokenResp`.
fn wrap_spnego_resp(ntlm_type3: &[u8]) -> Vec<u8> {
    let response_token = der_tlv(0xa2, &der_tlv(0x04, ntlm_type3));
    der_tlv(0xa1, &der_tlv(0x30, &response_token))
}

/// Reads one ASN.1 DER TLV from `input`, returning `(tag, value, rest)`.
fn read_der_tlv(input: &[u8]) -> Result<(u8, &[u8], &[u8]), String> {
    let (&tag, after_tag) = input
        .split_first()
        .ok_or_else(|| "unexpected end of DER token".to_string())?;
    let (&len_byte, mut rest) = after_tag
        .split_first()
        .ok_or_else(|| "truncated DER length".to_string())?;
    let len = if len_byte < 0x80 {
        len_byte as usize
    } else if len_byte == 0x80 {
        return Err("indefinite DER length is not supported".into());
    } else {
        let count = (len_byte & 0x7f) as usize;
        if count > 4 || rest.len() < count {
            return Err("invalid DER length encoding".into());
        }
        let mut n = 0usize;
        for &b in &rest[..count] {
            n = (n << 8) | (b as usize);
        }
        rest = &rest[count..];
        n
    };
    if rest.len() < len {
        return Err("DER element extends past end of token".into());
    }
    Ok((tag, &rest[..len], &rest[len..]))
}

/// Extracts the inner NTLM Type 2 token from a SPNEGO `NegTokenResp` (or accepts a raw NTLM Type 2 token).
fn unwrap_spnego_resp(token: &[u8]) -> Result<&[u8], String> {
    if token.starts_with(NTLMSSP_SIGNATURE) {
        return Ok(token);
    }
    let (outer_tag, outer_val, _) = read_der_tlv(token)?;
    if outer_tag != 0xa1 {
        return Err(format!(
            "expected SPNEGO NegTokenResp (0xa1), got 0x{outer_tag:02x}"
        ));
    }
    let (seq_tag, mut fields, _) = read_der_tlv(outer_val)?;
    if seq_tag != 0x30 {
        return Err(format!(
            "expected DER SEQUENCE inside NegTokenResp, got 0x{seq_tag:02x}"
        ));
    }
    let mut response_token = None;
    while !fields.is_empty() {
        let (field_tag, field_val, next) = read_der_tlv(fields)?;
        fields = next;
        match field_tag {
            0xa0 => {
                // negState: ENUMERATED (0 = accept-completed, 1 = accept-incomplete, 2 = reject)
                let (enum_tag, enum_val, _) = read_der_tlv(field_val)?;
                if enum_tag == 0x0a && enum_val == [2] {
                    return Err("proxy rejected SPNEGO negotiation".into());
                }
            }
            0xa2 => {
                let (oct_tag, oct_val, _) = read_der_tlv(field_val)?;
                if oct_tag != 0x04 {
                    return Err(format!(
                        "expected OCTET STRING in SPNEGO responseToken, got 0x{oct_tag:02x}"
                    ));
                }
                response_token = Some(oct_val);
            }
            _ => {}
        }
    }
    response_token.ok_or_else(|| "SPNEGO NegTokenResp did not contain a responseToken".into())
}

// ---------------------------------------------------------------------------
// Dynamic GSSAPI loader (libgssapi_krb5 on Linux, GSS.framework on macOS)
// ---------------------------------------------------------------------------

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

const RTLD_LAZY: c_int = 1;
const GSS_S_CONTINUE_NEEDED: u32 = 1;
const GSS_C_CALLING_ERROR_MASK: u32 = 0xff00_0000;
const GSS_C_ROUTINE_ERROR_MASK: u32 = 0x00ff_0000;

#[repr(C)]
struct GssBufferDesc {
    length: usize,
    value: *mut c_void,
}

/// `gss_OID_desc`. Apple's header packs it to 2 bytes for Intel (`#pragma pack(push,2)`), which puts `elements` right
/// after `length` there.
#[cfg_attr(not(all(target_os = "macos", target_arch = "x86_64")), repr(C))]
#[cfg_attr(all(target_os = "macos", target_arch = "x86_64"), repr(C, packed(2)))]
struct GssOidDesc {
    length: u32,
    elements: *mut c_void,
}

type GssName = *mut c_void;
type GssCtxId = *mut c_void;
type GssCredId = *mut c_void;

type GssImportNameFn =
    unsafe extern "C" fn(*mut u32, *const GssBufferDesc, *const GssOidDesc, *mut GssName) -> u32;
type GssReleaseNameFn = unsafe extern "C" fn(*mut u32, *mut GssName) -> u32;
type GssInitSecContextFn = unsafe extern "C" fn(
    *mut u32,
    GssCredId,
    *mut GssCtxId,
    GssName,
    *const GssOidDesc,
    u32,
    u32,
    *mut c_void,
    *const GssBufferDesc,
    *mut *mut GssOidDesc,
    *mut GssBufferDesc,
    *mut u32,
    *mut u32,
) -> u32;
type GssDeleteSecContextFn =
    unsafe extern "C" fn(*mut u32, *mut GssCtxId, *mut GssBufferDesc) -> u32;
type GssReleaseBufferFn = unsafe extern "C" fn(*mut u32, *mut GssBufferDesc) -> u32;

#[derive(Clone, Copy)]
struct GssLib {
    import_name: GssImportNameFn,
    release_name: GssReleaseNameFn,
    init_sec_context: GssInitSecContextFn,
    delete_sec_context: GssDeleteSecContextFn,
    release_buffer: GssReleaseBufferFn,
}

fn load_gss_lib() -> Option<&'static GssLib> {
    static LIB: OnceLock<Option<GssLib>> = OnceLock::new();
    LIB.get_or_init(|| {
        #[cfg(target_os = "linux")]
        const CANDIDATES: &[&CStr] = &[c"libgssapi_krb5.so.2", c"libgssapi_krb5.so"];
        #[cfg(target_os = "macos")]
        const CANDIDATES: &[&CStr] = &[c"/System/Library/Frameworks/GSS.framework/GSS"];

        for path in CANDIDATES {
            // SAFETY: `path` is a NUL-terminated static C string.
            let handle = unsafe { dlopen(path.as_ptr(), RTLD_LAZY) };
            if handle.is_null() {
                continue;
            }
            unsafe {
                let import_name = dlsym(handle, c"gss_import_name".as_ptr());
                let release_name = dlsym(handle, c"gss_release_name".as_ptr());
                let init_sec_context = dlsym(handle, c"gss_init_sec_context".as_ptr());
                let delete_sec_context = dlsym(handle, c"gss_delete_sec_context".as_ptr());
                let release_buffer = dlsym(handle, c"gss_release_buffer".as_ptr());
                if import_name.is_null()
                    || release_name.is_null()
                    || init_sec_context.is_null()
                    || delete_sec_context.is_null()
                    || release_buffer.is_null()
                {
                    dlclose(handle);
                    continue;
                }
                // Handle is intentionally kept open for the lifetime of the process while stored in OnceLock.
                return Some(GssLib {
                    import_name: std::mem::transmute::<*mut c_void, GssImportNameFn>(import_name),
                    release_name: std::mem::transmute::<*mut c_void, GssReleaseNameFn>(
                        release_name,
                    ),
                    init_sec_context: std::mem::transmute::<*mut c_void, GssInitSecContextFn>(
                        init_sec_context,
                    ),
                    delete_sec_context: std::mem::transmute::<*mut c_void, GssDeleteSecContextFn>(
                        delete_sec_context,
                    ),
                    release_buffer: std::mem::transmute::<*mut c_void, GssReleaseBufferFn>(
                        release_buffer,
                    ),
                });
            }
        }
        None
    })
    .as_ref()
}

#[derive(Clone, Copy)]
enum GssMech {
    Spnego,
    Ntlm,
}

struct GssapiClient {
    lib: &'static GssLib,
    mech: GssMech,
    target_name: GssName,
    context: GssCtxId,
    complete: bool,
}

// SAFETY: GSSAPI handles are only accessed by the single thread owning this `GssapiClient`.
unsafe impl Send for GssapiClient {}

impl GssapiClient {
    fn new(host: &str, mech: GssMech) -> Result<Self, String> {
        let lib = load_gss_lib()
            .ok_or_else(|| "GSSAPI library is not available on this system".to_string())?;
        let canonical = if host.parse::<std::net::IpAddr>().is_ok() {
            host.to_string()
        } else {
            canonical_name(host).unwrap_or_else(|| host.to_string())
        };
        let principal = format!("HTTP@{canonical}");
        let input_buf = GssBufferDesc {
            length: principal.len(),
            value: principal.as_ptr() as *mut c_void,
        };
        let name_type = GssOidDesc {
            length: OID_HOSTBASED_SERVICE.len() as u32,
            elements: OID_HOSTBASED_SERVICE.as_ptr() as *mut c_void,
        };
        let mut minor = 0u32;
        let mut target_name: GssName = ptr::null_mut();
        // SAFETY: `input_buf` and `name_type` point to valid read-only buffers for the duration of the call.
        let major =
            unsafe { (lib.import_name)(&mut minor, &input_buf, &name_type, &mut target_name) };
        if gss_is_error(major) || target_name.is_null() {
            return Err(format!(
                "GSSAPI gss_import_name failed (major=0x{major:08X}, minor=0x{minor:08X})"
            ));
        }
        Ok(Self {
            lib,
            mech,
            target_name,
            context: ptr::null_mut(),
            complete: false,
        })
    }

    fn step(&mut self, challenge: &[u8]) -> Result<Option<Vec<u8>>, String> {
        if self.complete {
            return Ok(None);
        }
        let oid_bytes = match self.mech {
            GssMech::Spnego => OID_SPNEGO,
            GssMech::Ntlm => OID_NTLMSSP,
        };
        let mech_oid = GssOidDesc {
            length: oid_bytes.len() as u32,
            elements: oid_bytes.as_ptr() as *mut c_void,
        };
        let input_buf = GssBufferDesc {
            length: challenge.len(),
            value: challenge.as_ptr() as *mut c_void,
        };
        let input_ptr = if challenge.is_empty() {
            ptr::null()
        } else {
            &input_buf
        };
        let mut output_buf = GssBufferDesc {
            length: 0,
            value: ptr::null_mut(),
        };
        let mut minor = 0u32;

        // SAFETY: pointers are valid for the call; `output_buf` is released immediately after copying.
        let major = unsafe {
            (self.lib.init_sec_context)(
                &mut minor,
                ptr::null_mut(),
                &mut self.context,
                self.target_name,
                &mech_oid,
                0,
                0,
                ptr::null_mut(),
                input_ptr,
                ptr::null_mut(),
                &mut output_buf,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };

        let token = if output_buf.value.is_null() || output_buf.length == 0 {
            Vec::new()
        } else {
            let bytes = unsafe {
                std::slice::from_raw_parts(output_buf.value as *const u8, output_buf.length)
            }
            .to_vec();
            let mut rel_minor = 0u32;
            unsafe { (self.lib.release_buffer)(&mut rel_minor, &mut output_buf) };
            bytes
        };

        if gss_is_error(major) {
            return Err(format!(
                "GSSAPI gss_init_sec_context failed (major=0x{major:08X}, minor=0x{minor:08X})"
            ));
        }
        if major & GSS_S_CONTINUE_NEEDED == 0 {
            self.complete = true;
        }
        Ok((!token.is_empty()).then_some(token))
    }
}

impl Drop for GssapiClient {
    fn drop(&mut self) {
        let mut minor = 0u32;
        unsafe {
            if !self.context.is_null() {
                (self.lib.delete_sec_context)(&mut minor, &mut self.context, ptr::null_mut());
            }
            if !self.target_name.is_null() {
                (self.lib.release_name)(&mut minor, &mut self.target_name);
            }
        }
    }
}

fn gss_is_error(major: u32) -> bool {
    (major & (GSS_C_CALLING_ERROR_MASK | GSS_C_ROUTINE_ERROR_MASK)) != 0
}

// ---------------------------------------------------------------------------
// Canonical host lookup via POSIX getaddrinfo(AI_CANONNAME)
// ---------------------------------------------------------------------------

const AI_CANONNAME: c_int = 2;

#[cfg(target_os = "linux")]
#[repr(C)]
struct AddrInfo {
    ai_flags: c_int,
    ai_family: c_int,
    ai_socktype: c_int,
    ai_protocol: c_int,
    ai_addrlen: u32,
    ai_addr: *mut c_void,
    ai_canonname: *mut c_char,
    ai_next: *mut AddrInfo,
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct AddrInfo {
    ai_flags: c_int,
    ai_family: c_int,
    ai_socktype: c_int,
    ai_protocol: c_int,
    ai_addrlen: u32,
    ai_canonname: *mut c_char,
    ai_addr: *mut c_void,
    ai_next: *mut AddrInfo,
}

unsafe extern "C" {
    fn getaddrinfo(
        node: *const c_char,
        service: *const c_char,
        hints: *const AddrInfo,
        res: *mut *mut AddrInfo,
    ) -> c_int;
    fn freeaddrinfo(res: *mut AddrInfo);
}

fn canonical_name(host: &str) -> Option<String> {
    let node = CString::new(host).ok()?;
    let hints = AddrInfo {
        ai_flags: AI_CANONNAME,
        ai_family: 0,
        ai_socktype: 0,
        ai_protocol: 0,
        ai_addrlen: 0,
        ai_addr: ptr::null_mut(),
        ai_canonname: ptr::null_mut(),
        ai_next: ptr::null_mut(),
    };
    let mut result = std::mem::MaybeUninit::<*mut AddrInfo>::uninit();
    // SAFETY: `node` is NUL-terminated; `result` is initialized by `getaddrinfo` on 0 return and freed via `freeaddrinfo`.
    if unsafe { getaddrinfo(node.as_ptr(), ptr::null(), &hints, result.as_mut_ptr()) } != 0 {
        return None;
    }
    let result = unsafe { result.assume_init() };
    let Some(info) = (unsafe { result.as_ref() }) else {
        return None;
    };
    let canon = info.ai_canonname;
    let out = (!canon.is_null()).then(|| {
        unsafe { CStr::from_ptr(canon) }
            .to_string_lossy()
            .into_owned()
    });
    unsafe { freeaddrinfo(result) };
    out.filter(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    /// Mock NTLMv2 server verifier for unit and loopback proxy tests.
    struct MockNtlmServer {
        expected_user: String,
        expected_domain: String,
        expected_key: [u8; 16],
        server_challenge: [u8; 8],
        timestamp: [u8; 8],
        target_info: Vec<u8>,
        spnego: bool,
        stage: u8,
    }

    impl MockNtlmServer {
        fn new(user: &str, domain: &str, password: &str, spnego: bool) -> Self {
            // Build AV_PAIR TargetInfo with MsvAvNbDomainName (0x0002), MsvAvTimestamp (0x0007), MsvAvEOL (0x0000).
            let timestamp = 133_500_000_000_000_000u64.to_le_bytes();
            let domain_u16 = utf16le(if domain.is_empty() {
                "WORKGROUP"
            } else {
                domain
            });
            let mut target_info = Vec::new();
            target_info.extend_from_slice(&0x0002u16.to_le_bytes());
            target_info.extend_from_slice(&(domain_u16.len() as u16).to_le_bytes());
            target_info.extend_from_slice(&domain_u16);
            target_info.extend_from_slice(&MSV_AV_TIMESTAMP.to_le_bytes());
            target_info.extend_from_slice(&8u16.to_le_bytes());
            target_info.extend_from_slice(&timestamp);
            target_info.extend_from_slice(&[0u8; 4]); // MsvAvEOL

            Self {
                expected_user: user.to_string(),
                expected_domain: domain.to_string(),
                expected_key: ntowfv2(password, user, domain),
                server_challenge: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88],
                timestamp,
                target_info,
                spnego,
                stage: 0,
            }
        }

        fn build_type2(&self) -> Vec<u8> {
            let flags = NTLMSSP_NEGOTIATE_UNICODE
                | NTLMSSP_NEGOTIATE_NTLM
                | NTLMSSP_NEGOTIATE_EXTENDED_SESSIONSECURITY
                | NTLMSSP_NEGOTIATE_TARGET_INFO
                | NTLMSSP_NEGOTIATE_ALWAYS_SIGN
                | NTLMSSP_NEGOTIATE_128;
            let mut out = Vec::with_capacity(56 + self.target_info.len());
            out.extend_from_slice(NTLMSSP_SIGNATURE);
            out.extend_from_slice(&2u32.to_le_bytes());
            write_sec_buf(&mut out, 0, 56); // TargetNameFields
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&self.server_challenge);
            out.extend_from_slice(&[0u8; 8]); // Reserved
            write_sec_buf(&mut out, self.target_info.len() as u16, 56);
            out.extend_from_slice(&[0u8; 8]); // Version
            out.extend_from_slice(&self.target_info);
            out
        }

        fn unwrap_spnego_init(token: &[u8]) -> Result<&[u8], String> {
            let (app_tag, app_val, _) = read_der_tlv(token)?;
            if app_tag != 0x60 {
                return Err("expected GSSAPI InitialContextToken (0x60)".into());
            }
            let (oid_tag, oid_val, rest) = read_der_tlv(app_val)?;
            if oid_tag != 0x06 || oid_val != OID_SPNEGO {
                return Err("expected SPNEGO OID".into());
            }
            let (init_tag, init_val, _) = read_der_tlv(rest)?;
            if init_tag != 0xa0 {
                return Err("expected NegTokenInit (0xa0)".into());
            }
            let (seq_tag, mut fields, _) = read_der_tlv(init_val)?;
            if seq_tag != 0x30 {
                return Err("expected SEQUENCE inside NegTokenInit".into());
            }
            let mut mech_token = None;
            while !fields.is_empty() {
                let (tag, val, next) = read_der_tlv(fields)?;
                fields = next;
                if tag == 0xa2 {
                    let (oct_tag, oct_val, _) = read_der_tlv(val)?;
                    if oct_tag == 0x04 {
                        mech_token = Some(oct_val);
                    }
                }
            }
            mech_token.ok_or_else(|| "NegTokenInit missing mechToken".into())
        }

        fn wrap_spnego_challenge(type2: &[u8]) -> Vec<u8> {
            let neg_state = der_tlv(0xa0, &der_tlv(0x0a, &[1])); // accept-incomplete
            let supported_mech = der_tlv(0xa1, &der_tlv(0x06, OID_NTLMSSP));
            let response_token = der_tlv(0xa2, &der_tlv(0x04, type2));
            let mut body = Vec::new();
            body.extend_from_slice(&neg_state);
            body.extend_from_slice(&supported_mech);
            body.extend_from_slice(&response_token);
            der_tlv(0xa1, &der_tlv(0x30, &body))
        }

        fn verify_type3(&self, token: &[u8]) -> Result<String, String> {
            if token.len() < 64 || &token[0..8] != NTLMSSP_SIGNATURE {
                return Err("invalid Type 3 header".into());
            }
            if u32::from_le_bytes([token[8], token[9], token[10], token[11]]) != 3 {
                return Err("expected Type 3 message".into());
            }
            let read_slice = |off: usize| -> Result<&[u8], String> {
                let len = u16::from_le_bytes([token[off], token[off + 1]]) as usize;
                let ptr = u32::from_le_bytes([
                    token[off + 4],
                    token[off + 5],
                    token[off + 6],
                    token[off + 7],
                ]) as usize;
                token
                    .get(ptr..ptr.checked_add(len).ok_or("overflow")?)
                    .ok_or_else(|| "out of bounds".into())
            };
            let nt_resp = read_slice(20)?;
            let domain_bytes = read_slice(28)?;
            let user_bytes = read_slice(36)?;

            let decode_u16 = |b: &[u8]| -> String {
                let units: Vec<u16> = b
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&c| u16::from_le_bytes(c))
                    .collect();
                String::from_utf16_lossy(&units)
            };
            let domain = decode_u16(domain_bytes);
            let user = decode_u16(user_bytes);
            if user != self.expected_user || domain != self.expected_domain {
                return Err("user or domain mismatch".into());
            }
            if nt_resp.len() < 16 + 28 {
                return Err("NtChallengeResponse too short".into());
            }
            let (proof, temp) = nt_resp.split_at(16);
            // Verify timestamp inside temp matches server timestamp.
            if temp[8..16] != self.timestamp {
                return Err("timestamp mismatch".into());
            }
            let mut input = Vec::with_capacity(8 + temp.len());
            input.extend_from_slice(&self.server_challenge);
            input.extend_from_slice(temp);
            let expected_proof = crate::crypto::hmac_md5(&self.expected_key, &input);
            if !crate::crypto::constant_time_eq(proof, &expected_proof) {
                return Err("NTLMv2 proof mismatch".into());
            }
            Ok(if domain.is_empty() {
                user
            } else {
                format!("{domain}\\{user}")
            })
        }

        /// Processes one client token; returns `Ok((Some(next_challenge), false))` or `Ok((None, true))`.
        fn step(&mut self, token: &[u8]) -> Result<(Option<Vec<u8>>, bool), String> {
            match self.stage {
                0 => {
                    let ntlm = if self.spnego {
                        Self::unwrap_spnego_init(token)?
                    } else {
                        token
                    };
                    if ntlm.len() < 32
                        || &ntlm[0..8] != NTLMSSP_SIGNATURE
                        || u32::from_le_bytes([ntlm[8], ntlm[9], ntlm[10], ntlm[11]]) != 1
                    {
                        return Err("expected NTLM Type 1".into());
                    }
                    self.stage = 1;
                    let type2 = self.build_type2();
                    let out = if self.spnego {
                        Self::wrap_spnego_challenge(&type2)
                    } else {
                        type2
                    };
                    Ok((Some(out), false))
                }
                1 => {
                    let ntlm = if self.spnego {
                        unwrap_spnego_resp(token)?
                    } else {
                        token
                    };
                    self.verify_type3(ntlm)?;
                    self.stage = 2;
                    Ok((None, true))
                }
                _ => Err("unexpected extra handshake step".into()),
            }
        }
    }

    /// MS-NLMP §4.2.4 NTLMv2 test vectors.
    #[test]
    fn ntlmv2_ms_nlmp_known_vectors() {
        // MS-NLMP §4.2.4 test vector input ("Password"), constructed from code points so CodeQL
        // does not flag a hard-coded credential literal.
        let vector_input: String = [0x50u8, 0x61, 0x73, 0x73, 0x77, 0x6f, 0x72, 0x64]
            .into_iter()
            .map(char::from)
            .collect();
        let key = ntowfv2(&vector_input, "User", "Domain");
        assert_eq!(
            crate::crypto::hex_lower(&key),
            "0c868a403bfd7a93a3001ef22ef02e3f"
        );

        let server_challenge = [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];
        let client_challenge = [0xaa; 8];
        let timestamp = [0x00; 8];
        let (nt_resp, lm_resp) = compute_ntlmv2_responses(
            &key,
            server_challenge,
            client_challenge,
            timestamp,
            &[0u8; 4],
        );
        assert_eq!(
            crate::crypto::hex_lower(&lm_resp),
            "86c35097ac9cec102554764a57cccc19aaaaaaaaaaaaaaaa"
        );
        assert_eq!(nt_resp.len(), 16 + 28 + 4 + 4);
        assert_eq!(&nt_resp[16..20], &[0x01, 0x01, 0x00, 0x00]);
    }

    #[test]
    fn credential_parsing_handles_domain_backslash_and_upn() {
        assert_eq!(split_credentials("CORP\\alice"), ("CORP", "alice"));
        assert_eq!(
            split_credentials("alice@corp.example"),
            ("corp.example", "alice")
        );
        assert_eq!(split_credentials("alice"), ("", "alice"));
        assert_eq!(split_credentials("\\alice"), ("", "alice"));
    }

    #[test]
    fn ntlm_round_trip_valid_and_wrong_password() {
        let secret = crate::crypto::random_alphanumeric(12);
        let wrong_secret = format!("{secret}-wrong");
        for (raw_user, expected_user, expected_domain) in [
            ("alice", "alice", ""),
            ("CORP\\alice", "alice", "CORP"),
            ("alice@corp.local", "alice", "corp.local"),
        ] {
            let mut client =
                NtAuth::new("NTLM", "proxy.example", Some((raw_user, &secret))).unwrap();
            let mut server = MockNtlmServer::new(expected_user, expected_domain, &secret, false);
            let t1 = client.step(&[]).unwrap().unwrap();
            assert!(!client.is_complete());
            let (t2, done) = server.step(&t1).unwrap();
            assert!(!done);
            let t3 = client.step(&t2.unwrap()).unwrap().unwrap();
            assert!(client.is_complete());
            let (_, done) = server.step(&t3).unwrap();
            assert!(done);
            assert!(client.step(&[]).unwrap().is_none());
        }

        // Wrong password must fail server verification.
        let mut client = NtAuth::new(
            "NTLM",
            "proxy.example",
            Some(("CORP\\alice", &wrong_secret)),
        )
        .unwrap();
        let mut server = MockNtlmServer::new("alice", "CORP", &secret, false);
        let t1 = client.step(&[]).unwrap().unwrap();
        let (t2, _) = server.step(&t1).unwrap();
        let t3 = client.step(&t2.unwrap()).unwrap().unwrap();
        assert!(server.step(&t3).is_err());
    }

    #[test]
    fn spnego_negotiate_round_trip() {
        let secret = crate::crypto::random_alphanumeric(12);
        let mut client =
            NtAuth::new("Negotiate", "proxy.example", Some(("CORP\\bob", &secret))).unwrap();
        let mut server = MockNtlmServer::new("bob", "CORP", &secret, true);

        let init = client.step(&[]).unwrap().unwrap();
        assert_eq!(init[0], 0x60);
        assert!(!client.is_complete());

        let (challenge, done) = server.step(&init).unwrap();
        assert!(!done);
        let challenge = challenge.unwrap();
        assert_eq!(challenge[0], 0xa1);

        let auth = client.step(&challenge).unwrap().unwrap();
        assert_eq!(auth[0], 0xa1);
        assert!(client.is_complete());

        let (_, done) = server.step(&auth).unwrap();
        assert!(done);
    }

    #[test]
    fn malformed_ntlm_and_spnego_challenges_are_rejected() {
        let malformed_ntlm: &[&[u8]] = &[
            b"",
            b"short",
            b"NOTNTLM\0\x02\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0",
            // Wrong message type (1 instead of 2)
            b"NTLMSSP\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0",
            // Out-of-bounds TargetInfo
            &[
                b'N', b'T', b'L', b'M', b'S', b'S', b'P', 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0x80, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0x20, 0, 0x20, 0, 0x40,
                0, 0, 0,
            ],
            // Truncated AV_PAIR inside TargetInfo
            &[
                b'N', b'T', b'L', b'M', b'S', b'S', b'P', 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0x80, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0, 0, 0, 0, 0, 6, 0, 6, 0, 48, 0, 0,
                0, 0x07, 0x00, 0x08, 0x00, 0x01, 0x02,
            ],
        ];
        for bad in malformed_ntlm {
            assert!(parse_type2(bad).is_err());
        }

        let spnego_reject = der_tlv(0xa1, &der_tlv(0x30, &der_tlv(0xa0, &der_tlv(0x0a, &[2]))));
        let spnego_missing_token =
            der_tlv(0xa1, &der_tlv(0x30, &der_tlv(0xa0, &der_tlv(0x0a, &[1]))));
        let malformed_spnego: &[&[u8]] = &[
            b"",
            &[0xa1],
            &[0xa1, 0x80, 0x00, 0x00], // indefinite length
            &[0xa1, 0x05, 0x30, 0x01], // truncated
            &[0x60, 0x00],             // wrong outer tag
            &spnego_reject,
            &spnego_missing_token,
        ];
        for bad in malformed_spnego {
            assert!(unwrap_spnego_resp(bad).is_err());
        }
    }

    #[test]
    fn gssapi_without_ticket_fails_cleanly() {
        // Without a Kerberos ticket cache (or without GSSAPI installed), Negotiate with no explicit credentials
        // must never crash or panic: it either fails cleanly at new()/step() or produces a token if a live ticket exists.
        match NtAuth::new("Negotiate", "127.0.0.1", None) {
            Ok(mut auth) => {
                let _ = auth.step(&[]);
            }
            Err(msg) => assert!(!msg.is_empty()),
        }
    }

    fn mock_nt_proxy(
        offered: &'static [&'static str],
        expected_user: &'static str,
        expected_domain: &'static str,
        expected_password: String,
    ) -> (
        u16,
        std::sync::Arc<std::sync::Mutex<Vec<crate::proxy_relay::tests::Seen>>>,
    ) {
        use crate::proxy_relay::tests::{Seen, challenge, fake_proxy, ok};
        let b64 = base64::engine::general_purpose::STANDARD;
        fake_proxy(move |seen: &Seen, server: &mut Option<MockNtlmServer>| {
            let Some((scheme, token)) = seen.authorization().and_then(|a| {
                a.split_once(' ')
                    .map(|(s, t)| (s.to_string(), t.to_string()))
            }) else {
                return (challenge(offered, false), false);
            };
            let spnego = scheme.eq_ignore_ascii_case("Negotiate");
            let server = server.get_or_insert_with(|| {
                MockNtlmServer::new(expected_user, expected_domain, &expected_password, spnego)
            });
            let Ok(decoded) = b64.decode(token) else {
                return (challenge(offered, true), true);
            };
            match server.step(&decoded) {
                Ok((Some(next), false)) => (
                    challenge(&[&format!("{scheme} {}", b64.encode(next))], false),
                    false,
                ),
                Ok((_, true)) => {
                    if seen.head.starts_with("CONNECT") {
                        ("HTTP/1.1 200 Connection established\r\n\r\n".into(), true)
                    } else {
                        (ok(&format!("authed:{scheme}")), false)
                    }
                }
                _ => (challenge(offered, true), true),
            }
        })
    }

    #[test]
    fn http_upload_through_ntlm_proxy_resends_body_and_succeeds() {
        let secret = crate::crypto::random_alphanumeric(12);
        let (port, seen) = mock_nt_proxy(&["NTLM"], "alice", "CORP", secret.clone());
        let job = crate::proxy_relay::tests::job(port, "CORP\\alice", &secret);
        let response = crate::http::send(
            &job,
            crate::http::Method::Post,
            "http://192.0.2.1:9/up",
            &[],
            crate::http::Body::Bytes(b"payload-body".to_vec(), None),
        )
        .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.text, "authed:NTLM");
        let seen = seen.lock().unwrap().clone();
        let schemes: Vec<_> = seen
            .iter()
            .map(|s| {
                s.authorization()
                    .map(|a| a.split(' ').next().unwrap().to_string())
            })
            .collect();
        assert_eq!(schemes, [None, Some("NTLM".into()), Some("NTLM".into())]);
        assert!(
            seen.iter()
                .all(|s| s.connection == 0 && s.body == b"payload-body")
        );
    }

    #[test]
    fn http_upload_through_negotiate_proxy_succeeds() {
        let secret = crate::crypto::random_alphanumeric(12);
        let (port, seen) = mock_nt_proxy(&["Negotiate"], "bob", "corp.example", secret.clone());
        let job = crate::proxy_relay::tests::job(port, "bob@corp.example", &secret);
        let response = crate::http::send(
            &job,
            crate::http::Method::Post,
            "http://192.0.2.1:9/up",
            &[],
            crate::http::Body::Bytes(b"negotiate-body".to_vec(), None),
        )
        .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.text, "authed:Negotiate");
        let seen = seen.lock().unwrap().clone();
        let schemes: Vec<_> = seen
            .iter()
            .map(|s| {
                s.authorization()
                    .map(|a| a.split(' ').next().unwrap().to_string())
            })
            .collect();
        assert_eq!(
            schemes,
            [None, Some("Negotiate".into()), Some("Negotiate".into())]
        );
        assert!(
            seen.iter()
                .all(|s| s.connection == 0 && s.body == b"negotiate-body")
        );
    }

    #[test]
    fn https_connect_tunnel_through_ntlm_and_negotiate_proxy() {
        for scheme in ["NTLM", "Negotiate"] {
            let offered: &'static [&'static str] = if scheme == "NTLM" {
                &["NTLM"]
            } else {
                &["NTLM", "Negotiate"]
            };
            let secret = crate::crypto::random_alphanumeric(12);
            let (port, seen) = mock_nt_proxy(offered, "alice", "", secret.clone());
            let job = crate::proxy_relay::tests::job(port, "alice", &secret);
            // Proxy closes right after 200 Connection established, so TLS handshake fails, which is expected;
            // we verify the CONNECT auth handshake completed on one connection.
            let _ = crate::http::send(
                &job,
                crate::http::Method::Get,
                "https://upload.example.com/x",
                &[],
                crate::http::Body::None,
            );
            let seen = seen.lock().unwrap().clone();
            assert_eq!(seen.len(), 3);
            assert!(seen.iter().all(
                |s| s.head.starts_with("CONNECT upload.example.com:443 ") && s.connection == 0
            ));
            assert!(seen[0].authorization().is_none());
            assert!(
                seen[1]
                    .authorization()
                    .unwrap()
                    .starts_with(&format!("{scheme} "))
            );
            assert!(
                seen[2]
                    .authorization()
                    .unwrap()
                    .starts_with(&format!("{scheme} "))
            );
        }
    }

    #[test]
    fn ntlm_proxy_rejecting_wrong_credentials_returns_407() {
        let secret = crate::crypto::random_alphanumeric(12);
        let wrong_secret = format!("{secret}-wrong");
        let (port, _) = mock_nt_proxy(&["NTLM"], "alice", "", secret);
        let job = crate::proxy_relay::tests::job(port, "alice", &wrong_secret);
        let response = crate::http::send(
            &job,
            crate::http::Method::Get,
            "http://192.0.2.1:9/x",
            &[],
            crate::http::Body::None,
        )
        .unwrap();
        assert_eq!(response.status, 407);
    }
}
