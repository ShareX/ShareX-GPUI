//! Private key files for SFTP. `russh` reads the OpenSSH, PKCS#8 and PuTTY formats; the older encrypted PEM files
//! (`DEK-Info`), which OpenSSL, PuTTYgen's export and `ssh-keygen -m PEM` write, are decrypted here, as SSH.NET does in
//! the C# app.

use base64::Engine;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit};
use russh::keys::{Error, PrivateKey};
use std::path::Path;

/// The key in the file at `path`, in UTF-8 or the encodings text editors save.
pub(crate) fn load(path: &Path, passphrase: Option<&str>) -> Result<PrivateKey, Error> {
    let text = sharex_core::files::read_text(path)?;
    match encrypted_pem(&text) {
        Some(pem) => {
            let plain = pem.decrypt(passphrase.ok_or(Error::KeyIsEncrypted)?.as_bytes()).ok_or(Error::CouldNotReadKey)?;
            russh::keys::decode_secret_key(&plain, None)
        }
        None => russh::keys::decode_secret_key(&text, passphrase),
    }
}

/// A PEM private key encrypted as OpenSSL's traditional format does.
struct EncryptedPem<'a> {
    /// `RSA PRIVATE KEY` or `EC PRIVATE KEY`.
    label: &'a str,
    cipher: &'a str,
    iv: Vec<u8>,
    data: Vec<u8>,
}

/// The key of `text` when it is an [`EncryptedPem`].
fn encrypted_pem(text: &str) -> Option<EncryptedPem<'_>> {
    let mut lines = text.lines().map(str::trim).skip_while(|l| !l.starts_with("-----BEGIN "));
    let label = lines.next()?.strip_prefix("-----BEGIN ")?.strip_suffix("-----")?;
    let (mut dek, mut body) = (None, String::new());
    for line in lines.take_while(|l| !l.starts_with("-----END ")) {
        match line.split_once(':') {
            Some(("DEK-Info", value)) => dek = value.trim().split_once(','),
            Some(_) => {}
            None => body.push_str(line),
        }
    }
    let (cipher, iv) = dek?;
    let iv = (0..iv.len()).step_by(2).map(|i| u8::from_str_radix(iv.get(i..i + 2)?, 16).ok()).collect::<Option<_>>()?;
    Some(EncryptedPem { label, cipher, iv, data: base64::engine::general_purpose::STANDARD.decode(body).ok()? })
}

impl EncryptedPem<'_> {
    /// The key as a PEM text without encryption, or `None` for a wrong passphrase or a cipher not known here.
    fn decrypt(&self, passphrase: &[u8]) -> Option<String> {
        let data = match self.cipher {
            "AES-128-CBC" => self.decrypt_with::<cbc::Decryptor<aes::Aes128>>(passphrase, 16),
            "AES-192-CBC" => self.decrypt_with::<cbc::Decryptor<aes::Aes192>>(passphrase, 24),
            "AES-256-CBC" => self.decrypt_with::<cbc::Decryptor<aes::Aes256>>(passphrase, 32),
            "DES-EDE3-CBC" => self.decrypt_with::<cbc::Decryptor<des::TdesEde3>>(passphrase, 24),
            _ => None,
        }?;
        Some(format!("-----BEGIN {0}-----\n{1}\n-----END {0}-----\n", self.label, base64::engine::general_purpose::STANDARD.encode(data)))
    }

    fn decrypt_with<D: BlockModeDecrypt + KeyIvInit>(&self, passphrase: &[u8], key_length: usize) -> Option<Vec<u8>> {
        // The salt is the start of the initialization vector.
        let key = derive_key(passphrase, self.iv.get(..8)?, key_length);
        let mut data = self.data.clone();
        let length = D::new_from_slices(&key, &self.iv).ok()?.decrypt_padded::<Pkcs7>(&mut data).ok()?.len();
        data.truncate(length);
        Some(data)
    }
}

/// `EVP_BytesToKey` with MD5 and one round.
fn derive_key(passphrase: &[u8], salt: &[u8], length: usize) -> Vec<u8> {
    let mut key: Vec<u8> = Vec::new();
    while key.len() < length {
        let last = key.len().saturating_sub(16);
        let digest = crate::crypto::md5(&[&key[last..], passphrase, salt].concat());
        key.extend(digest);
    }
    key.truncate(length);
    key
}

#[cfg(test)]
mod tests {
    use super::*;
    use cbc::cipher::BlockModeEncrypt;
    use russh::keys::HashAlg;

    #[test]
    fn what_openssl_encrypted_is_decrypted() {
        // Encrypted with the key that `openssl enc -aes-256-cbc -md md5 -k pass1 -S 0102030405060708 -P` prints. It holds
        // a text in place of a key.
        let text = "-----BEGIN EC PRIVATE KEY-----\r\nProc-Type: 4,ENCRYPTED\r\nDEK-Info: AES-256-CBC,01020304050607080910111213141516\r\n\r\n\
                    H0CBzBFWvskNj/9UW74CeMy4+DSUeb/A\r\nGy+pXTyfGwo=\r\n-----END EC PRIVATE KEY-----\r\n";
        let decrypted = encrypted_pem(text).unwrap().decrypt(b"pass1").unwrap();
        let body = base64::engine::general_purpose::STANDARD.decode(decrypted.lines().nth(1).unwrap()).unwrap();
        assert_eq!(body, b"A key made by OpenSSL");
    }

    fn encrypt<E: BlockModeEncrypt + KeyIvInit>(data: &[u8], cipher: &str, key_length: usize, iv: &[u8]) -> String {
        let key = derive_key(b"pass1", &iv[..8], key_length);
        let mut buffer = [data, &[0; 16]].concat();
        let encrypted = E::new_from_slices(&key, iv).unwrap().encrypt_padded::<Pkcs7>(&mut buffer, data.len()).unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(encrypted);
        let iv = crate::crypto::hex_lower(iv).to_uppercase();
        format!("-----BEGIN EC PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: {cipher},{iv}\n\n{encoded}\n-----END EC PRIVATE KEY-----\n")
    }

    #[test]
    fn encrypted_pem_keys_are_read() {
        let der = rcgen::KeyPair::generate().unwrap().serialize_der();
        let encode = |der: &[u8]| base64::engine::general_purpose::STANDARD.encode(der);
        let plain = format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n", encode(&der));
        let path = sharex_test_support::temp_path("encrypted-pem");
        let read = |text: &str, passphrase: Option<&str>| {
            // A text editor may have put a byte order mark before it.
            std::fs::write(&path, format!("\u{feff}{text}")).unwrap();
            load(&path, passphrase).map(|key| key.public_key().fingerprint(HashAlg::Sha256).to_string())
        };
        let expected = read(&plain, None).unwrap();
        let iv: [u8; 16] = std::array::from_fn(|i| i as u8 + 1);
        for text in [
            encrypt::<cbc::Encryptor<aes::Aes128>>(&der, "AES-128-CBC", 16, &iv),
            encrypt::<cbc::Encryptor<aes::Aes192>>(&der, "AES-192-CBC", 24, &iv),
            encrypt::<cbc::Encryptor<aes::Aes256>>(&der, "AES-256-CBC", 32, &iv),
            encrypt::<cbc::Encryptor<des::TdesEde3>>(&der, "DES-EDE3-CBC", 24, &iv[..8]),
        ] {
            assert_eq!(read(&text, Some("pass1")).unwrap(), expected);
            assert!(matches!(read(&text, None), Err(Error::KeyIsEncrypted)));
            assert!(read(&text, Some("wrong")).is_err());
            // Damaged headers are an error, not a panic.
            assert!(read(&text.replace("CBC,01", "CBC,0"), Some("pass1")).is_err());
            assert!(read(&text.replace("CBC,", "CFB,"), Some("pass1")).is_err());
        }
    }
}
