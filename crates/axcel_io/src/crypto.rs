//! Workbooks encrypted with a password to open them ([MS-OFFCRYPTO]): a
//! compound file whose `EncryptedPackage` stream is the package, encrypted
//! as its `EncryptionInfo` stream says. Both schemes Excel has written are
//! read: agile (Excel 2010 on) and standard (Excel 2007). Agile is
//! written, as Excel 365 writes it: AES-256, SHA-512 and 100,000 rounds.

use std::io::{Cursor, Read, Write};

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::Mac;
use sha2::Digest;

use crate::Error;

const INFO: &str = "/EncryptionInfo";
const PACKAGE: &str = "/EncryptedPackage";
const BLOCK: usize = 16;
/// The package is encrypted in pieces of this many bytes, each with an
/// initialisation vector of its own.
const SEGMENT: usize = 4096;
const ROUNDS: u32 = 100_000;
/// Most rounds the format allows, which bounds the time a file can ask for.
const MAX_ROUNDS: u32 = 10_000_000;

/// What each value kept with the key is encrypted with, besides the
/// password.
const VERIFIER_INPUT: [u8; 8] = [0xfe, 0xa7, 0xd2, 0x76, 0x3b, 0x4b, 0x9e, 0x79];
const VERIFIER_VALUE: [u8; 8] = [0xd7, 0xaa, 0x0f, 0x6d, 0x30, 0x61, 0x34, 0x4e];
const KEY_VALUE: [u8; 8] = [0x14, 0x6e, 0x0b, 0xe7, 0xab, 0xac, 0xd0, 0xd6];
const HMAC_KEY: [u8; 8] = [0x5f, 0xb2, 0xad, 0x01, 0x0c, 0xb9, 0xe1, 0xf6];
const HMAC_VALUE: [u8; 8] = [0xa0, 0x67, 0x7f, 0x02, 0xb2, 0x2c, 0x84, 0x33];

/// The package held in the encrypted file `bytes`, opened with `password`:
/// [`Error::WrongPassword`] when it does not open it.
pub(crate) fn decrypt(bytes: &[u8], password: &str) -> Result<Vec<u8>, Error> {
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes))?;
    let info = stream(&mut file, INFO)?;
    let package = stream(&mut file, PACKAGE)?;
    let version = (u16_at(&info, 0)?, u16_at(&info, 2)?);
    match version {
        (4, 4) => decrypt_agile(info.get(8..).unwrap_or_default(), &package, password),
        (2..=4, 2) => decrypt_standard(&info, &package, password),
        _ => Err(bad(
            "the workbook is encrypted in a way axcel does not know",
        )),
    }
}

fn stream(file: &mut cfb::CompoundFile<Cursor<&[u8]>>, name: &str) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    file.open_stream(name)?.read_to_end(&mut out)?;
    Ok(out)
}

fn bad(message: &str) -> Error {
    Error::Corrupt(message.to_owned())
}

fn damaged() -> Error {
    bad("its encryption cannot be read")
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, Error> {
    let b = bytes.get(at..at + 2).ok_or_else(damaged)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, Error> {
    let b = bytes.get(at..at + 4).ok_or_else(damaged)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// The package in a decrypted stream: its length, then its bytes and
/// padding.
fn unpadded(size: &[u8], mut package: Vec<u8>) -> Result<Vec<u8>, Error> {
    let size = size.get(..8).ok_or_else(damaged)?;
    let size = u64::from_le_bytes(size.try_into().expect("eight bytes"));
    if size > package.len() as u64 {
        return Err(damaged());
    }
    package.truncate(size as usize);
    Ok(package)
}

// ---- Ciphers and hashes ------------------------------------------------

enum Aes {
    Bits128(Box<aes::Aes128>),
    Bits192(Box<aes::Aes192>),
    Bits256(Box<aes::Aes256>),
}

impl Aes {
    fn new(key: &[u8]) -> Result<Self, Error> {
        Ok(match key.len() {
            16 => Self::Bits128(Box::new(aes::Aes128::new(GenericArray::from_slice(key)))),
            24 => Self::Bits192(Box::new(aes::Aes192::new(GenericArray::from_slice(key)))),
            32 => Self::Bits256(Box::new(aes::Aes256::new(GenericArray::from_slice(key)))),
            _ => return Err(damaged()),
        })
    }

    fn encrypt_block(&self, block: &mut [u8]) {
        let block = GenericArray::from_mut_slice(block);
        match self {
            Self::Bits128(c) => c.encrypt_block(block),
            Self::Bits192(c) => c.encrypt_block(block),
            Self::Bits256(c) => c.encrypt_block(block),
        }
    }

    fn decrypt_block(&self, block: &mut [u8]) {
        let block = GenericArray::from_mut_slice(block);
        match self {
            Self::Bits128(c) => c.decrypt_block(block),
            Self::Bits192(c) => c.decrypt_block(block),
            Self::Bits256(c) => c.decrypt_block(block),
        }
    }

    /// Decrypts whole blocks in place, each chained to the one before.
    fn decrypt_chain(&self, iv: &[u8], data: &mut [u8]) {
        let mut previous: [u8; BLOCK] = iv[..BLOCK].try_into().expect("a block");
        for block in data.as_chunks_mut::<BLOCK>().0 {
            let encrypted = *block;
            self.decrypt_block(block);
            xor(block, &previous);
            previous = encrypted;
        }
    }

    /// Encrypts whole blocks in place, each chained to the one before.
    fn encrypt_chain(&self, iv: &[u8], data: &mut [u8]) {
        let mut previous: [u8; BLOCK] = iv[..BLOCK].try_into().expect("a block");
        for block in data.as_chunks_mut::<BLOCK>().0 {
            xor(block, &previous);
            self.encrypt_block(block);
            previous = *block;
        }
    }
}

fn xor(block: &mut [u8], with: &[u8]) {
    for (b, w) in block.iter_mut().zip(with) {
        *b ^= w;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    fn named(name: &str) -> Result<Self, Error> {
        Ok(match name {
            "SHA1" | "SHA-1" => Self::Sha1,
            "SHA256" | "SHA-256" => Self::Sha256,
            "SHA384" | "SHA-384" => Self::Sha384,
            "SHA512" | "SHA-512" => Self::Sha512,
            _ => {
                return Err(bad(
                    "the workbook is encrypted with a hash axcel does not know",
                ));
            }
        })
    }

    fn of(self, parts: &[&[u8]]) -> Vec<u8> {
        fn run<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut d = D::new();
            parts.iter().for_each(|p| d.update(p));
            d.finalize().to_vec()
        }
        match self {
            Self::Sha1 => run::<sha1::Sha1>(parts),
            Self::Sha256 => run::<sha2::Sha256>(parts),
            Self::Sha384 => run::<sha2::Sha384>(parts),
            Self::Sha512 => run::<sha2::Sha512>(parts),
        }
    }

    /// The hash of a password: salted, then hashed again `rounds` times.
    fn of_password(self, salt: &[u8], password: &str, rounds: u32) -> Vec<u8> {
        let mut hash = self.of(&[salt, &utf16(password)]);
        for i in 0..rounds {
            hash = self.of(&[&i.to_le_bytes(), &hash]);
        }
        hash
    }

    fn hmac(self, key: &[u8], data: &[u8]) -> Vec<u8> {
        macro_rules! run {
            ($d:ty) => {{
                let mut mac = <hmac::Hmac<$d> as Mac>::new_from_slice(key).expect("any length");
                mac.update(data);
                mac.finalize().into_bytes().to_vec()
            }};
        }
        match self {
            Self::Sha1 => run!(sha1::Sha1),
            Self::Sha256 => run!(sha2::Sha256),
            Self::Sha384 => run!(sha2::Sha384),
            Self::Sha512 => run!(sha2::Sha512),
        }
    }
}

/// `bytes` cut, or filled up with 0x36, to `len`.
fn fitted(mut bytes: Vec<u8>, len: usize) -> Vec<u8> {
    bytes.resize(len, 0x36);
    bytes
}

// ---- Agile -------------------------------------------------------------

/// How `keyData` or a password's `encryptedKey` encrypts.
struct Agile {
    salt: Vec<u8>,
    key_len: usize,
    hash_len: usize,
    hash: Hash,
}

impl Agile {
    fn read(tag: &Attributes) -> Result<Self, Error> {
        if tag.get("cipherAlgorithm")? != "AES" || tag.get("cipherChaining")? != "ChainingModeCBC" {
            return Err(bad(
                "the workbook is encrypted with a cipher axcel does not know",
            ));
        }
        if tag.number("blockSize")? as usize != BLOCK {
            return Err(damaged());
        }
        Ok(Self {
            salt: tag.bytes("saltValue")?,
            key_len: tag.number("keyBits")? as usize / 8,
            hash_len: tag.number("hashSize")? as usize,
            hash: Hash::named(tag.get("hashAlgorithm")?)?,
        })
    }

    /// The initialisation vector for the piece of the file `block` names.
    fn iv(&self, block: &[u8]) -> Vec<u8> {
        fitted(self.hash.of(&[&self.salt, block]), BLOCK)
    }

    /// The cipher for a value the password itself encrypts.
    fn password_cipher(&self, hashed: &[u8], block: &[u8]) -> Result<Aes, Error> {
        Aes::new(&fitted(self.hash.of(&[hashed, block]), self.key_len))
    }
}

/// The attributes of one element of the `EncryptionInfo` XML.
struct Attributes(Vec<(String, String)>);

impl Attributes {
    fn of(xml: &str, element: &str) -> Result<Self, Error> {
        use quick_xml::events::Event;
        let mut reader = quick_xml::Reader::from_str(xml);
        loop {
            match reader.read_event() {
                Ok(Event::Start(e) | Event::Empty(e)) if e.local_name().as_ref() == element => {
                    let read = |a: quick_xml::events::attributes::Attribute<'_>| {
                        let name = a.key.as_ref().to_owned();
                        (name, a.value.clone().into_owned())
                    };
                    return Ok(Self(e.attributes().flatten().map(read).collect()));
                }
                Ok(Event::Eof) | Err(_) => return Err(damaged()),
                _ => {}
            }
        }
    }

    fn get(&self, name: &str) -> Result<&str, Error> {
        let found = self.0.iter().find(|(n, _)| n == name);
        found.map(|(_, v)| v.as_str()).ok_or_else(damaged)
    }

    fn number(&self, name: &str) -> Result<u32, Error> {
        self.get(name)?.parse().map_err(|_| damaged())
    }

    fn bytes(&self, name: &str) -> Result<Vec<u8>, Error> {
        BASE64.decode(self.get(name)?).map_err(|_| damaged())
    }

    /// Bytes that are whole blocks of a cipher.
    fn blocks(&self, name: &str) -> Result<Vec<u8>, Error> {
        let bytes = self.bytes(name)?;
        let whole = !bytes.is_empty() && bytes.len().is_multiple_of(BLOCK);
        whole.then_some(bytes).ok_or_else(damaged)
    }
}

fn decrypt_agile(info: &[u8], package: &[u8], password: &str) -> Result<Vec<u8>, Error> {
    let xml = std::str::from_utf8(info).map_err(|_| damaged())?;
    let data = Agile::read(&Attributes::of(xml, "keyData")?)?;
    let tag = Attributes::of(xml, "encryptedKey")?;
    let by_password = Agile::read(&tag)?;
    let rounds = tag.number("spinCount")?;
    if rounds > MAX_ROUNDS {
        return Err(damaged());
    }
    let hashed = by_password
        .hash
        .of_password(&by_password.salt, password, rounds);
    let iv = fitted(by_password.salt.clone(), BLOCK);
    let open = |name: &str, block: &[u8]| -> Result<Vec<u8>, Error> {
        let mut value = tag.blocks(name)?;
        let cipher = by_password.password_cipher(&hashed, block)?;
        cipher.decrypt_chain(&iv, &mut value);
        Ok(value)
    };
    let mut input = open("encryptedVerifierHashInput", &VERIFIER_INPUT)?;
    input.truncate(by_password.salt.len());
    let mut expected = open("encryptedVerifierHashValue", &VERIFIER_VALUE)?;
    expected.truncate(by_password.hash_len);
    if by_password.hash.of(&[&input]) != expected {
        return Err(Error::WrongPassword);
    }
    let mut key = open("encryptedKeyValue", &KEY_VALUE)?;
    key.truncate(data.key_len);
    let cipher = Aes::new(&key)?;

    // The package is what was encrypted, if its keyed hash says so.
    if let Ok(tag) = Attributes::of(xml, "dataIntegrity") {
        let open = |name: &str, block: &[u8]| -> Result<Vec<u8>, Error> {
            let mut value = tag.blocks(name)?;
            cipher.decrypt_chain(&data.iv(block), &mut value);
            value.truncate(data.hash_len);
            Ok(value)
        };
        let hmac_key = open("encryptedHmacKey", &HMAC_KEY)?;
        if data.hash.hmac(&hmac_key, package) != open("encryptedHmacValue", &HMAC_VALUE)? {
            return Err(bad("its contents were changed after it was encrypted"));
        }
    }

    let (size, encrypted) = package.split_at_checked(8).ok_or_else(damaged)?;
    let mut out = encrypted.to_vec();
    for (i, segment) in out.chunks_mut(SEGMENT).enumerate() {
        cipher.decrypt_chain(&data.iv(&(i as u32).to_le_bytes()), segment);
    }
    unpadded(size, out)
}

/// `package` encrypted with `password`, as the compound file Excel opens.
pub(crate) fn encrypt(package: &[u8], password: &str) -> Result<Vec<u8>, Error> {
    let new = || -> Result<Agile, Error> {
        Ok(Agile {
            salt: random(BLOCK)?,
            key_len: 32,
            hash_len: 64,
            hash: Hash::Sha512,
        })
    };
    let (data, by_password) = (new()?, new()?);
    let key = random(data.key_len)?;
    let cipher = Aes::new(&key)?;

    let mut stream = (package.len() as u64).to_le_bytes().to_vec();
    stream.extend_from_slice(package);
    stream.resize(8 + package.len().next_multiple_of(BLOCK), 0);
    for (i, segment) in stream[8..].chunks_mut(SEGMENT).enumerate() {
        cipher.encrypt_chain(&data.iv(&(i as u32).to_le_bytes()), segment);
    }

    let hashed = by_password
        .hash
        .of_password(&by_password.salt, password, ROUNDS);
    let seal = |mut value: Vec<u8>, block: &[u8]| -> Result<String, Error> {
        let cipher = by_password.password_cipher(&hashed, block)?;
        cipher.encrypt_chain(&by_password.salt, &mut value);
        Ok(BASE64.encode(value))
    };
    let input = random(BLOCK)?;
    let verifier = seal(by_password.hash.of(&[&input]), &VERIFIER_VALUE)?;
    let input = seal(input, &VERIFIER_INPUT)?;
    let sealed_key = seal(key, &KEY_VALUE)?;

    let hmac_key = random(data.hash_len)?;
    let mut hmac = data.hash.hmac(&hmac_key, &stream);
    cipher.encrypt_chain(&data.iv(&HMAC_VALUE), &mut hmac);
    let mut hmac_key = hmac_key;
    cipher.encrypt_chain(&data.iv(&HMAC_KEY), &mut hmac_key);

    let how = |salt: &[u8]| {
        format!(
            r#"saltSize="16" blockSize="16" keyBits="256" hashSize="64" cipherAlgorithm="AES" cipherChaining="ChainingModeCBC" hashAlgorithm="SHA512" saltValue="{}""#,
            BASE64.encode(salt)
        )
    };
    let xml = format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            "\r\n",
            r#"<encryption xmlns="http://schemas.microsoft.com/office/2006/encryption" "#,
            r#"xmlns:p="http://schemas.microsoft.com/office/2006/keyEncryptor/password">"#,
            r#"<keyData {}/>"#,
            r#"<dataIntegrity encryptedHmacKey="{}" encryptedHmacValue="{}"/>"#,
            r#"<keyEncryptors><keyEncryptor "#,
            r#"uri="http://schemas.microsoft.com/office/2006/keyEncryptor/password">"#,
            r#"<p:encryptedKey spinCount="{}" {} encryptedVerifierHashInput="{}" "#,
            r#"encryptedVerifierHashValue="{}" encryptedKeyValue="{}"/>"#,
            r#"</keyEncryptor></keyEncryptors></encryption>"#
        ),
        how(&data.salt),
        BASE64.encode(hmac_key),
        BASE64.encode(hmac),
        ROUNDS,
        how(&by_password.salt),
        input,
        verifier,
        sealed_key,
    );
    let mut info = vec![4, 0, 4, 0, 0x40, 0, 0, 0];
    info.extend_from_slice(xml.as_bytes());

    let mut file =
        cfb::CompoundFile::create_with_version(cfb::Version::V3, Cursor::new(Vec::new()))?;
    write_data_spaces(&mut file)?;
    file.create_stream(INFO)?.write_all(&info)?;
    file.create_stream(PACKAGE)?.write_all(&stream)?;
    file.flush()?;
    Ok(file.into_inner().into_inner())
}

fn random(len: usize) -> Result<Vec<u8>, Error> {
    let mut out = vec![0; len];
    getrandom::fill(&mut out).map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
    Ok(out)
}

/// The streams that say `EncryptedPackage` is encrypted, the same in every
/// file.
fn write_data_spaces(file: &mut cfb::CompoundFile<Cursor<Vec<u8>>>) -> Result<(), Error> {
    // A length in bytes, then the text, filled up to four bytes.
    let text = |t: &str| {
        let bytes = utf16(t);
        let mut out = (bytes.len() as u32).to_le_bytes().to_vec();
        out.extend(bytes);
        out.resize(out.len().next_multiple_of(4), 0);
        out
    };
    let numbers = |n: &[u32]| -> Vec<u8> { n.iter().flat_map(|n| n.to_le_bytes()).collect() };
    // Version 1.0 to read, to update and to write.
    let versions = numbers(&[1, 1, 1]);
    let entry = [text("EncryptedPackage"), text("StrongEncryptionDataSpace")].concat();
    let transform = text("{FF9A3F03-56EF-4613-BDD5-5A41C1D07246}");
    file.create_storage("/\u{6}DataSpaces")?;
    file.create_storage("/\u{6}DataSpaces/DataSpaceInfo")?;
    file.create_storage("/\u{6}DataSpaces/TransformInfo")?;
    file.create_storage("/\u{6}DataSpaces/TransformInfo/StrongEncryptionTransform")?;
    for (name, parts) in [
        (
            "Version",
            vec![text("Microsoft.Container.DataSpaces"), versions.clone()],
        ),
        (
            "DataSpaceMap",
            vec![numbers(&[8, 1, entry.len() as u32 + 12, 1, 0]), entry],
        ),
        (
            "DataSpaceInfo/StrongEncryptionDataSpace",
            vec![numbers(&[8, 1]), text("StrongEncryptionTransform")],
        ),
        (
            "TransformInfo/StrongEncryptionTransform/\u{6}Primary",
            vec![
                numbers(&[transform.len() as u32 + 8, 1]),
                transform,
                text("Microsoft.Container.EncryptionTransform"),
                versions,
                numbers(&[0, 0, 0, 4]),
            ],
        ),
    ] {
        file.create_stream(format!("/\u{6}DataSpaces/{name}"))?
            .write_all(&parts.concat())?;
    }
    Ok(())
}

// ---- Standard ----------------------------------------------------------

fn decrypt_standard(info: &[u8], package: &[u8], password: &str) -> Result<Vec<u8>, Error> {
    const AES_128: u32 = 0x660E;
    const AES_256: u32 = 0x6610;
    const STANDARD_ROUNDS: u32 = 50_000;
    let header = u32_at(info, 8)? as usize;
    let algorithm = u32_at(info, 12 + 8)?;
    let key_len = u32_at(info, 12 + 16)? as usize / 8;
    if !(AES_128..=AES_256).contains(&algorithm) || !matches!(key_len, 16 | 24 | 32) {
        return Err(bad(
            "the workbook is encrypted with a cipher axcel does not know",
        ));
    }
    // The verifier follows: a salt's length and 16 bytes of it, 16
    // encrypted bytes, their hash's length, and that hash encrypted.
    let verifier = 12usize.checked_add(header).ok_or_else(damaged)?;
    let part = |at: usize, len: usize| {
        let start = verifier.checked_add(at).ok_or_else(damaged)?;
        info.get(start..start + len).ok_or_else(damaged)
    };
    let hash = Hash::Sha1;
    let hashed = hash.of_password(part(4, 16)?, password, STANDARD_ROUNDS);
    let last = hash.of(&[&hashed, &0u32.to_le_bytes()]);
    let half = |with: u8| {
        let mut block = [with; 64];
        xor(&mut block, &last);
        hash.of(&[&block])
    };
    let mut key = [half(0x36), half(0x5c)].concat();
    key.truncate(key_len);
    let cipher = Aes::new(&key)?;
    let open = |bytes: &[u8]| {
        let mut out = bytes.to_vec();
        out.as_chunks_mut::<BLOCK>()
            .0
            .iter_mut()
            .for_each(|b| cipher.decrypt_block(b));
        out
    };
    let (input, expected) = (open(part(20, 16)?), open(part(40, 32)?));
    if hash.of(&[&input])[..] != expected[..20] {
        return Err(Error::WrongPassword);
    }
    let (size, encrypted) = package.split_at_checked(8).ok_or_else(damaged)?;
    unpadded(size, open(encrypted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_encrypted_opens_with_its_password_only() {
        for len in [0, 1, 15, 16, 4095, 4096, 4097, 100_000] {
            let package: Vec<u8> = (0..len).map(|i: u32| (i * 31 % 251) as u8).collect();
            let file = encrypt(&package, "pässword 1").unwrap();
            assert_eq!(decrypt(&file, "pässword 1").unwrap(), package, "{len}");
            assert!(matches!(
                decrypt(&file, "password 1"),
                Err(Error::WrongPassword)
            ));
        }
        let twice = [
            encrypt(b"same", "a").unwrap(),
            encrypt(b"same", "a").unwrap(),
        ];
        assert_ne!(twice[0], twice[1], "salted afresh");
    }

    #[test]
    fn a_changed_or_cut_off_file_is_refused_without_panicking() {
        let file = encrypt(&[7; 9000], "a").unwrap();
        // The package's stream is most of the file.
        let mut changed = file.clone();
        let middle = changed.len() / 2;
        changed[middle] ^= 1;
        assert!(decrypt(&changed, "a").is_err());
        assert!(decrypt(&file[..file.len() / 2], "a").is_err());
        for cut in (0..file.len()).step_by(511) {
            // Only what pads out the end may be missing.
            if let Ok(package) = decrypt(&file[..cut], "a") {
                assert_eq!(package, [7; 9000], "{cut}");
            }
        }
    }

    /// A file laid out as Excel 2007 wrote them.
    #[test]
    fn standard_encryption_opens() {
        let (password, salt) = ("old", [9u8; 16]);
        let hash = Hash::Sha1;
        let last = hash.of(&[&hash.of_password(&salt, password, 50_000), &[0; 4]]);
        let half = |with: u8| {
            let mut block = [with; 64];
            xor(&mut block, &last);
            hash.of(&[&block])
        };
        let key = [half(0x36), half(0x5c)].concat()[..16].to_vec();
        let cipher = Aes::new(&key).unwrap();
        let seal = |bytes: &[u8]| {
            let mut out = bytes.to_vec();
            out.resize(bytes.len().next_multiple_of(BLOCK), 0);
            out.as_chunks_mut::<BLOCK>()
                .0
                .iter_mut()
                .for_each(|b| cipher.encrypt_block(b));
            out
        };
        let mut info = vec![3, 0, 2, 0, 0x24, 0, 0, 0];
        let header: Vec<u8> = [0x24u32, 0, 0x660E, 0x8004, 128, 0x18, 0, 0]
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        info.extend((header.len() as u32).to_le_bytes());
        info.extend(header);
        info.extend(16u32.to_le_bytes());
        info.extend(salt);
        info.extend(seal(&[5; 16]));
        info.extend(20u32.to_le_bytes());
        info.extend(seal(&hash.of(&[&[5; 16]])));
        let mut package = 11u64.to_le_bytes().to_vec();
        package.extend(seal(b"the package"));
        assert_eq!(
            decrypt_standard(&info, &package, password).unwrap(),
            b"the package"
        );
        assert!(matches!(
            decrypt_standard(&info, &package, "new"),
            Err(Error::WrongPassword)
        ));
    }
}
