//! Ciphers and hashes, all of them those of Windows (CNG).

use std::fmt;
use std::ptr::{null, null_mut, write_volatile};
use std::sync::atomic::{Ordering, compiler_fence};

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_AES_CBC_ALG_HANDLE, BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_HMAC_SHA256_ALG_HANDLE, BCRYPT_KEY_HANDLE,
    BCRYPT_SHA1_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDecrypt, BCryptDeriveKeyPBKDF2, BCryptDestroyHash,
    BCryptDestroyKey, BCryptDuplicateHash, BCryptFinishHash, BCryptGenerateSymmetricKey, BCryptHashData,
};

/// Windows did not do it.
#[derive(Debug)]
pub struct Refused;

fn done(answer: i32) -> Result<(), Refused> {
    if answer < 0 { Err(Refused) } else { Ok(()) }
}

/// What the owner of an archive typed. It never shows in what is printed, and leaves the memory with its last copy.
#[derive(Clone)]
pub struct Password(String);

impl Password {
    pub fn new(words: String) -> Self {
        Self(words)
    }

    pub fn words(&self) -> &str {
        &self.0
    }

    /// In the letters that Windows itself uses, two bytes each.
    pub fn wide(&self) -> Secret {
        Secret(self.0.encode_utf16().flat_map(u16::to_le_bytes).collect())
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Password")
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        // The memory of the text goes on as bytes, which may be wiped.
        wipe(&mut std::mem::take(&mut self.0).into_bytes());
    }
}

/// Bytes that leave the memory when nobody needs them any more: keys, and what they are made of.
#[derive(Clone, PartialEq)]
pub struct Secret(pub Vec<u8>);

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: the byte is there and nobody else has it. Plain writing would be left out, as nobody reads it again.
        unsafe { write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// AES in blocks that hang together (CBC). A key of 16 bytes is AES-128, one of 32 bytes AES-256.
pub struct Aes {
    key: BCRYPT_KEY_HANDLE,
    before: [u8; Self::BLOCK],
}

// SAFETY: a key of CNG may go from thread to thread, as long as one alone uses it at a time.
unsafe impl Send for Aes {}

impl Aes {
    pub const BLOCK: usize = 16;

    pub fn new(key: &[u8], before: [u8; Self::BLOCK]) -> Result<Self, Refused> {
        let mut made = null_mut();
        // SAFETY: Windows copies the key, and makes the object itself when it gets no place for it.
        done(unsafe {
            BCryptGenerateSymmetricKey(BCRYPT_AES_CBC_ALG_HANDLE, &raw mut made, null_mut(), 0, key.as_ptr(), key.len() as u32, 0)
        })?;
        Ok(Self { key: made, before })
    }

    /// Goes on behind a block other than the last one that was opened.
    pub fn go_behind(&mut self, before: [u8; Self::BLOCK]) {
        self.before = before;
    }

    /// Opens whole blocks in their place.
    pub fn open(&mut self, blocks: &mut [u8]) -> Result<(), Refused> {
        let (length, mut opened) = (blocks.len() as u32, 0);
        if !blocks.len().is_multiple_of(Self::BLOCK) {
            return Err(Refused);
        }
        let place = blocks.as_mut_ptr();
        // SAFETY: input and output are the same place, which Windows allows. It writes as many bytes as it reads, and the last
        // block goes into `before` for the next call.
        let answer = unsafe {
            BCryptDecrypt(
                self.key,
                place,
                length,
                null(),
                self.before.as_mut_ptr(),
                Self::BLOCK as u32,
                place,
                length,
                &raw mut opened,
                0,
            )
        };
        done(answer)?;
        if opened == length { Ok(()) } else { Err(Refused) }
    }
}

impl Drop for Aes {
    fn drop(&mut self) {
        // SAFETY: nobody else has this key.
        unsafe { BCryptDestroyKey(self.key) };
    }
}

/// A hash over bytes that come one after the other.
struct Hash<const N: usize>(BCRYPT_HASH_HANDLE);

impl<const N: usize> Hash<N> {
    fn new(kind: BCRYPT_ALG_HANDLE, secret: &[u8]) -> Result<Self, Refused> {
        let mut made = null_mut();
        // Hashes that take no secret refuse even an empty one.
        let place = if secret.is_empty() { null() } else { secret.as_ptr() };
        // SAFETY: Windows copies the secret, and makes the object itself when it gets no place for it.
        done(unsafe { BCryptCreateHash(kind, &raw mut made, null_mut(), 0, place, secret.len() as u32, 0) })?;
        Ok(Self(made))
    }

    fn add(&mut self, bytes: &[u8]) -> Result<(), Refused> {
        for part in bytes.chunks(1 << 30) {
            // SAFETY: only reads the bytes that are there.
            done(unsafe { BCryptHashData(self.0, part.as_ptr(), part.len() as u32, 0) })?;
        }
        Ok(())
    }

    fn told(self) -> Result<[u8; N], Refused> {
        let mut sum = [0; N];
        // SAFETY: writes as many bytes as the hash has, and refuses another number.
        done(unsafe { BCryptFinishHash(self.0, sum.as_mut_ptr(), N as u32, 0) })?;
        Ok(sum)
    }

    fn so_far(&self) -> Result<Self, Refused> {
        let mut made = null_mut();
        // SAFETY: as in `new`.
        done(unsafe { BCryptDuplicateHash(self.0, &raw mut made, null_mut(), 0, 0) })?;
        Ok(Self(made))
    }
}

impl<const N: usize> Drop for Hash<N> {
    fn drop(&mut self) {
        // SAFETY: nobody else has this hash.
        unsafe { BCryptDestroyHash(self.0) };
    }
}

pub struct Sha1(Hash<20>);

impl Sha1 {
    pub fn new() -> Result<Self, Refused> {
        Hash::new(BCRYPT_SHA1_ALG_HANDLE, &[]).map(Self)
    }

    pub fn add(&mut self, bytes: &[u8]) -> Result<(), Refused> {
        self.0.add(bytes)
    }

    /// Of all bytes until now; more may follow.
    pub fn so_far(&self) -> Result<[u8; 20], Refused> {
        self.0.so_far()?.told()
    }
}

pub struct Sha256(Hash<32>);

impl Sha256 {
    pub fn new() -> Result<Self, Refused> {
        Hash::new(BCRYPT_SHA256_ALG_HANDLE, &[]).map(Self)
    }

    pub fn add(&mut self, bytes: &[u8]) -> Result<(), Refused> {
        self.0.add(bytes)
    }

    pub fn told(self) -> Result<[u8; 32], Refused> {
        self.0.told()
    }
}

/// The hash of bytes together with a key (HMAC of SHA-256).
pub fn keyed_sum(key: &[u8], bytes: &[u8]) -> Result<[u8; 32], Refused> {
    let mut hash = Hash::new(BCRYPT_HMAC_SHA256_ALG_HANDLE, key)?;
    hash.add(bytes)?;
    hash.told()
}

/// A key out of a password, hashed so many times (PBKDF2 with HMAC of SHA-256).
pub fn stretched(password: &[u8], salt: &[u8], times: u64) -> Result<Secret, Refused> {
    let mut key = Secret(vec![0; 32]);
    // SAFETY: only reads the password and the salt, and writes as many bytes as the key has.
    done(unsafe {
        BCryptDeriveKeyPBKDF2(
            BCRYPT_HMAC_SHA256_ALG_HANDLE,
            password.as_ptr(),
            password.len() as u32,
            salt.as_ptr(),
            salt.len() as u32,
            times,
            key.0.as_mut_ptr(),
            key.0.len() as u32,
            0,
        )
    })?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(text: &str) -> Vec<u8> {
        text.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()).collect()
    }

    #[test]
    fn blocks_open_as_the_standard_says() {
        // NIST SP 800-38A, F.2.2 and F.2.6.
        let before = bytes("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let wanted = bytes("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
        for (key, closed) in [
            ("2b7e151628aed2a6abf7158809cf4f3c", "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2"),
            (
                "603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4",
                "f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d",
            ),
        ] {
            let mut blocks = bytes(closed);
            let mut aes = Aes::new(&bytes(key), before).unwrap();
            let (first, second) = blocks.split_at_mut(16);
            aes.open(first).unwrap();
            aes.open(second).unwrap();
            assert_eq!(blocks, wanted);
            assert!(aes.open(&mut [0; 15]).is_err());
        }
    }

    #[test]
    fn hashes_are_those_of_the_standards() {
        let mut one = Sha1::new().unwrap();
        one.add(b"a").unwrap();
        assert_ne!(one.so_far().unwrap(), [0; 20]);
        one.add(b"bc").unwrap();
        assert_eq!(one.so_far().unwrap()[..], bytes("a9993e364706816aba3e25717850c26c9cd0d89d"));
        let mut two = Sha256::new().unwrap();
        two.add(b"abc").unwrap();
        assert_eq!(two.told().unwrap()[..], bytes("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
        // RFC 4231, the second case, and RFC 7914, chapter 11.
        let sum = keyed_sum(b"Jefe", b"what do ya want for nothing?").unwrap();
        assert_eq!(sum[..], bytes("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"));
        let key = stretched(b"passwd", b"salt", 1).unwrap();
        assert_eq!(key.0, bytes("55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc"));
    }

    #[test]
    fn a_password_is_not_printed() {
        assert_eq!(format!("{:?}", Some(Password::new("open sesame".into()))), "Some(Password)");
    }
}
