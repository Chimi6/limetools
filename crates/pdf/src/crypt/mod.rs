//! The standard security handler (ISO 32000-2, 7.6.4): opening files
//! encrypted with RC4 (40 to 128 bits, revisions 2 to 4), AES-128
//! (revision 4) and AES-256 (revisions 5 and 6), with the user or the
//! owner password; and writing AES-256 revision 6, the only method PDF 2.0
//! keeps.
//!
//! Split agreed with Sublime: *writing* encryption (`Encryptor`, the
//! Protect tool) is limetools'. *Reading* it (`Decryptor`) is
//! TEMPORARY(sublime): decryption-for-reading belongs to Sublime's object
//! model and moves there with its `sublime::pdf` facade.
//!
//! MD5 and SHA-2 come from limetools' own `hash` module; AES and RC4 are
//! written here (FIPS 197, checked against its vectors).

pub mod aes;
pub mod md5;
pub mod rc4;
pub mod sha2;

use crate::cos::{Dictionary, Object, dict_get};
use md5::{Md5, md5};

/// The 32 bytes a short password is padded with (Algorithm 2, step a).
const PADDING: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08,
    0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CryptError {
    /// Neither the user nor the owner password matches.
    Password,
    /// A handler or method this module does not implement.
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Method {
    Identity,
    Rc4,
    Aes128,
    Aes256,
}

/// What opening an encrypted file found out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Security {
    /// The standard handler's revision (2 to 6).
    pub revision: u8,
    /// Key length in bits.
    pub bits: u16,
    /// "rc4", "aes-128" or "aes-256".
    pub method: &'static str,
    /// The /P permission bits.
    pub permissions: i32,
    /// Opened with the owner password (or an empty user password that
    /// grants nothing more: false).
    pub owner: bool,
}

/// Decrypts the strings and streams of a file opened with a password.
pub struct Decryptor {
    key: Vec<u8>,
    strings: Method,
    streams: Method,
    encrypt_metadata: bool,
    pub security: Security,
}

fn method_of(name: Option<&[u8]>) -> Method {
    match name {
        Some(b"V2") => Method::Rc4,
        Some(b"AESV2") => Method::Aes128,
        Some(b"AESV3") => Method::Aes256,
        _ => Method::Identity,
    }
}

/// A password as the handler wants it: Latin-1 (PDFDocEncoding) bytes for
/// revisions 2 to 4 when every character fits, else its UTF-8; at most
/// 127 bytes of UTF-8 for revisions 5 and 6.
fn password_bytes(password: &str, revision: u8) -> Vec<u8> {
    if revision >= 5 {
        let mut bytes = password.as_bytes().to_vec();
        bytes.truncate(127);
        return bytes;
    }
    if password.chars().all(|c| (c as u32) < 256) {
        password.chars().map(|c| c as u8).collect()
    } else {
        password.as_bytes().to_vec()
    }
}

fn padded(password: &[u8]) -> [u8; 32] {
    let mut out = PADDING;
    let n = password.len().min(32);
    out[..n].copy_from_slice(&password[..n]);
    out[n..].copy_from_slice(&PADDING[..32 - n]);
    out
}

fn bytes_of<'a>(dictionary: &'a Dictionary, key: &[u8]) -> &'a [u8] {
    match dict_get(dictionary, key) {
        Some(Object::String(bytes)) => bytes,
        _ => &[],
    }
}

impl Decryptor {
    /// Authenticates `password` (tried as the user password, then as the
    /// owner's) against an /Encrypt dictionary and the file's first ID.
    pub fn open(encrypt: &Dictionary, id0: &[u8], password: &str) -> Result<Decryptor, CryptError> {
        if dict_get(encrypt, b"Filter").and_then(Object::as_name) != Some(b"Standard") {
            return Err(CryptError::Unsupported);
        }
        let int = |key: &[u8]| dict_get(encrypt, key).and_then(Object::as_integer);
        let v = int(b"V").unwrap_or(0);
        let revision = int(b"R").unwrap_or(0) as u8;
        let permissions = int(b"P").unwrap_or(-1) as u32 as i32;
        let encrypt_metadata = !matches!(
            dict_get(encrypt, b"EncryptMetadata"),
            Some(Object::Bool(false))
        );
        let (strings, streams) = match v {
            1 | 2 => (Method::Rc4, Method::Rc4),
            4 | 5 => {
                let filters = dict_get(encrypt, b"CF").and_then(Object::as_dictionary);
                let lookup = |key: &[u8]| -> Method {
                    let name = dict_get(encrypt, key).and_then(Object::as_name);
                    match name {
                        None | Some(b"Identity") => Method::Identity,
                        Some(name) => method_of(
                            filters
                                .and_then(|f| dict_get(f, name))
                                .and_then(Object::as_dictionary)
                                .and_then(|f| dict_get(f, b"CFM"))
                                .and_then(Object::as_name),
                        ),
                    }
                };
                (lookup(b"StrF"), lookup(b"StmF"))
            }
            _ => return Err(CryptError::Unsupported),
        };
        let o = bytes_of(encrypt, b"O");
        let u = bytes_of(encrypt, b"U");
        let (key, owner) = if revision >= 5 {
            open_aes256(encrypt, revision, o, u, password)?
        } else if (2..=4).contains(&revision) {
            let bits = if v == 1 {
                40
            } else {
                int(b"Length").unwrap_or(40).clamp(40, 128)
            };
            let n = (bits as usize / 8).clamp(5, 16);
            let context = Legacy {
                o,
                u,
                p: permissions,
                id0,
                revision,
                n,
                encrypt_metadata,
            };
            let pw = password_bytes(password, revision);
            if let Some(key) = context.user_key(&pw) {
                (key, false)
            } else if let Some(key) = context.owner_key(&pw) {
                (key, true)
            } else {
                return Err(CryptError::Password);
            }
        } else {
            return Err(CryptError::Unsupported);
        };
        let method = match streams.max(strings) {
            Method::Aes256 => "aes-256",
            Method::Aes128 => "aes-128",
            _ => "rc4",
        };
        Ok(Decryptor {
            security: Security {
                revision,
                bits: (key.len() * 8) as u16,
                method,
                permissions,
                owner,
            },
            key,
            strings,
            streams,
            encrypt_metadata,
        })
    }

    fn object_key(&self, method: Method, number: u32, generation: u16) -> Vec<u8> {
        if method == Method::Aes256 {
            return self.key.clone();
        }
        let mut hasher = Md5::new();
        hasher.update(&self.key);
        hasher.update(&number.to_le_bytes()[..3]);
        hasher.update(&generation.to_le_bytes());
        if method == Method::Aes128 {
            hasher.update(b"sAlT");
        }
        let digest = hasher.finish();
        digest[..(self.key.len() + 5).min(16)].to_vec()
    }

    fn apply(&self, method: Method, number: u32, generation: u16, data: &[u8]) -> Vec<u8> {
        match method {
            Method::Identity => data.to_vec(),
            Method::Rc4 => {
                let mut out = data.to_vec();
                rc4::rc4(&self.object_key(method, number, generation), &mut out);
                out
            }
            Method::Aes128 | Method::Aes256 => {
                aes::decrypt_pdf(&self.object_key(method, number, generation), data)
            }
        }
    }

    pub fn decrypt_string(&self, number: u32, generation: u16, data: &[u8]) -> Vec<u8> {
        self.apply(self.strings, number, generation, data)
    }

    /// A stream's data, unless it is one the handler leaves in the clear:
    /// a cross-reference stream, metadata when /EncryptMetadata is false,
    /// or a stream naming the Identity crypt filter.
    pub fn decrypt_stream(
        &self,
        number: u32,
        generation: u16,
        dictionary: &Dictionary,
        data: &[u8],
    ) -> Vec<u8> {
        if !self.stream_is_encrypted(dictionary) {
            return data.to_vec();
        }
        self.apply(self.streams, number, generation, data)
    }

    pub fn stream_is_encrypted(&self, dictionary: &Dictionary) -> bool {
        let kind = dict_get(dictionary, b"Type").and_then(Object::as_name);
        if kind == Some(b"XRef") {
            return false;
        }
        if kind == Some(b"Metadata") && !self.encrypt_metadata {
            return false;
        }
        // A /Crypt filter first in the chain picks the stream's own filter;
        // only Identity is met in practice.
        let first_crypt = match dict_get(dictionary, b"Filter") {
            Some(Object::Name(name)) => name == b"Crypt",
            Some(Object::Array(items)) => items.first().and_then(Object::as_name) == Some(b"Crypt"),
            _ => false,
        };
        !first_crypt
    }

    /// Decrypts every string in an object loaded from the file (not from
    /// an object stream, whose strings are covered by the stream's own
    /// encryption).
    pub fn decrypt_object(&self, number: u32, generation: u16, object: &mut Object) {
        match object {
            Object::String(bytes) => *bytes = self.decrypt_string(number, generation, bytes),
            Object::Array(items) => {
                for item in items {
                    self.decrypt_object(number, generation, item);
                }
            }
            Object::Dictionary(dictionary) | Object::Stream(dictionary, _) => {
                for (_, value) in dictionary.0.iter_mut() {
                    self.decrypt_object(number, generation, value);
                }
            }
            _ => {}
        }
    }
}

/// Revisions 2 to 4: MD5 and RC4.
struct Legacy<'a> {
    o: &'a [u8],
    u: &'a [u8],
    p: i32,
    id0: &'a [u8],
    revision: u8,
    n: usize,
    encrypt_metadata: bool,
}

impl Legacy<'_> {
    /// Algorithm 2: the file key from a user password.
    fn key(&self, password: &[u8]) -> Vec<u8> {
        let mut hasher = Md5::new();
        hasher.update(&padded(password));
        hasher.update(&self.o[..self.o.len().min(32)]);
        hasher.update(&self.p.to_le_bytes());
        hasher.update(self.id0);
        if self.revision >= 4 && !self.encrypt_metadata {
            hasher.update(&[0xff; 4]);
        }
        let mut digest = hasher.finish();
        if self.revision >= 3 {
            for _ in 0..50 {
                digest = md5(&digest[..self.n]);
            }
        }
        digest[..self.n].to_vec()
    }

    /// Algorithms 4 to 6: the key when `password` is the user password.
    fn user_key(&self, password: &[u8]) -> Option<Vec<u8>> {
        let key = self.key(password);
        if self.revision == 2 {
            let mut check = PADDING;
            rc4::rc4(&key, &mut check);
            return (self.u.get(..32) == Some(&check[..])).then_some(key);
        }
        let mut hasher = Md5::new();
        hasher.update(&PADDING);
        hasher.update(self.id0);
        let mut check = hasher.finish();
        rc4::rc4(&key, &mut check);
        for i in 1..=19u8 {
            let round: Vec<u8> = key.iter().map(|k| k ^ i).collect();
            rc4::rc4(&round, &mut check);
        }
        (self.u.get(..16) == Some(&check[..])).then_some(key)
    }

    /// Algorithm 7: the owner password unlocks the user password in /O.
    fn owner_key(&self, password: &[u8]) -> Option<Vec<u8>> {
        let mut digest = md5(&padded(password));
        if self.revision >= 3 {
            for _ in 0..50 {
                digest = md5(&digest);
            }
        }
        let key = &digest[..self.n];
        let mut user = self.o.get(..32)?.to_vec();
        if self.revision == 2 {
            rc4::rc4(key, &mut user);
        } else {
            for i in (0..=19u8).rev() {
                let round: Vec<u8> = key.iter().map(|k| k ^ i).collect();
                rc4::rc4(&round, &mut user);
            }
        }
        self.user_key(&user)
    }
}

/// Algorithm 2.B (revision 6), or plain SHA-256 (revision 5).
fn hash_password(revision: u8, password: &[u8], salt: &[u8], udata: &[u8]) -> [u8; 32] {
    let mut input = Vec::with_capacity(password.len() + salt.len() + udata.len());
    input.extend_from_slice(password);
    input.extend_from_slice(salt);
    input.extend_from_slice(udata);
    let mut k = sha2::sha256(&input).to_vec();
    if revision < 6 {
        return k.try_into().expect("32 bytes");
    }
    let mut round = 0u32;
    let mut e: Vec<u8> = Vec::new();
    while round < 64 || u32::from(*e.last().unwrap_or(&0)) > round - 32 {
        let mut k1 = Vec::with_capacity(64 * (password.len() + k.len() + udata.len()));
        for _ in 0..64 {
            k1.extend_from_slice(password);
            k1.extend_from_slice(&k);
            k1.extend_from_slice(udata);
        }
        let aes = aes::Aes::new(&k[..16]).expect("16 bytes");
        let iv: [u8; 16] = k[16..32].try_into().expect("16 bytes");
        aes.cbc_encrypt(&iv, &mut k1);
        e = k1;
        let sum: u32 = e[..16].iter().map(|&b| u32::from(b)).sum();
        k = match sum % 3 {
            0 => sha2::sha256(&e).to_vec(),
            1 => sha2::sha384(&e).to_vec(),
            _ => sha2::sha512(&e).to_vec(),
        };
        round += 1;
    }
    k[..32].try_into().expect("32 bytes")
}

/// AES-256-CBC with a zero IV and no padding, for /UE and /OE.
fn wrap_key(key: &[u8; 32], data: &mut [u8], encrypt: bool) {
    let aes = aes::Aes::new(key).expect("32 bytes");
    if encrypt {
        aes.cbc_encrypt(&[0; 16], data);
    } else {
        aes.cbc_decrypt(&[0; 16], data);
    }
}

fn open_aes256(
    encrypt: &Dictionary,
    revision: u8,
    o: &[u8],
    u: &[u8],
    password: &str,
) -> Result<(Vec<u8>, bool), CryptError> {
    if o.len() < 48 || u.len() < 48 {
        return Err(CryptError::Unsupported);
    }
    let pw = password_bytes(password, revision);
    let unwrap = |intermediate: [u8; 32], wrapped: &[u8]| -> Result<Vec<u8>, CryptError> {
        let mut key: Vec<u8> = wrapped.get(..32).ok_or(CryptError::Unsupported)?.to_vec();
        wrap_key(&intermediate, &mut key, false);
        Ok(key)
    };
    if hash_password(revision, &pw, &u[32..40], &[]) == u[..32] {
        let intermediate = hash_password(revision, &pw, &u[40..48], &[]);
        return Ok((unwrap(intermediate, bytes_of(encrypt, b"UE"))?, false));
    }
    if hash_password(revision, &pw, &o[32..40], &u[..48]) == o[..32] {
        let intermediate = hash_password(revision, &pw, &o[40..48], &u[..48]);
        return Ok((unwrap(intermediate, bytes_of(encrypt, b"OE"))?, true));
    }
    Err(CryptError::Password)
}

/// A deterministic random generator for salts, keys and IVs: AES-256 in
/// counter mode keyed by SHA-256 of the caller's seed (the browser's
/// `crypto.getRandomValues`, passed in, since the module has no imports).
pub struct Random {
    aes: aes::Aes,
    counter: u128,
}

impl Random {
    pub fn new(seed: &[u8]) -> Random {
        Random {
            aes: aes::Aes::new(&sha2::sha256(seed)).expect("32 bytes"),
            counter: 0,
        }
    }

    pub fn fill(&mut self, out: &mut [u8]) {
        for chunk in out.chunks_mut(16) {
            let mut block = self.counter.to_le_bytes();
            self.counter += 1;
            self.aes.encrypt_block(&mut block);
            chunk.copy_from_slice(&block[..chunk.len()]);
        }
    }

    pub fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        self.fill(&mut out);
        out
    }
}

/// Permission bits a protected file grants (ISO 32000-2, Table 22).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    pub print: bool,
    pub modify: bool,
    pub copy: bool,
    pub annotate: bool,
    pub fill_forms: bool,
    pub accessibility: bool,
    pub assemble: bool,
    pub print_high: bool,
}

impl Permissions {
    pub const ALL: Permissions = Permissions {
        print: true,
        modify: true,
        copy: true,
        annotate: true,
        fill_forms: true,
        accessibility: true,
        assemble: true,
        print_high: true,
    };

    /// The /P value: reserved bits 7, 8 and 13 to 32 set, 1 and 2 clear.
    pub fn bits(self) -> i32 {
        let mut p: u32 = 0xFFFF_F0C0;
        for (on, bit) in [
            (self.print, 3),
            (self.modify, 4),
            (self.copy, 5),
            (self.annotate, 6),
            (self.fill_forms, 9),
            (self.accessibility, 10),
            (self.assemble, 11),
            (self.print_high, 12),
        ] {
            if on {
                p |= 1 << (bit - 1);
            }
        }
        p as i32
    }

    pub fn from_bits(p: i32) -> Permissions {
        let on = |bit: u32| (p as u32) & (1 << (bit - 1)) != 0;
        Permissions {
            print: on(3),
            modify: on(4),
            copy: on(5),
            annotate: on(6),
            fill_forms: on(9),
            accessibility: on(10),
            assemble: on(11),
            print_high: on(12),
        }
    }
}

/// Encrypts a file being written with AES-256 (revision 6).
pub struct Encryptor {
    key: [u8; 32],
    random: Random,
    /// The /Encrypt dictionary to write.
    pub dictionary: Dictionary,
}

impl Encryptor {
    pub fn new(user: &str, owner: &str, permissions: Permissions, seed: &[u8]) -> Encryptor {
        let mut random = Random::new(seed);
        let key: [u8; 32] = random.bytes();
        let user = password_bytes(user, 6);
        let owner = password_bytes(owner, 6);
        let (u_validation, u_key_salt): ([u8; 8], [u8; 8]) = (random.bytes(), random.bytes());
        let mut u = hash_password(6, &user, &u_validation, &[]).to_vec();
        u.extend_from_slice(&u_validation);
        u.extend_from_slice(&u_key_salt);
        let mut ue = key;
        wrap_key(&hash_password(6, &user, &u_key_salt, &[]), &mut ue, true);
        let (o_validation, o_key_salt): ([u8; 8], [u8; 8]) = (random.bytes(), random.bytes());
        let mut o = hash_password(6, &owner, &o_validation, &u).to_vec();
        o.extend_from_slice(&o_validation);
        o.extend_from_slice(&o_key_salt);
        let mut oe = key;
        wrap_key(&hash_password(6, &owner, &o_key_salt, &u), &mut oe, true);
        let p = permissions.bits();
        let mut perms = [0u8; 16];
        perms[..4].copy_from_slice(&p.to_le_bytes());
        perms[4..8].copy_from_slice(&[0xff; 4]);
        perms[8] = b'T';
        perms[9..12].copy_from_slice(b"adb");
        random.fill(&mut perms[12..]);
        aes::Aes::new(&key)
            .expect("32 bytes")
            .encrypt_block(&mut perms);
        let name = |n: &[u8]| Object::Name(n.to_vec());
        let filter = Dictionary(vec![
            (b"AuthEvent".to_vec(), name(b"DocOpen")),
            (b"CFM".to_vec(), name(b"AESV3")),
            (b"Length".to_vec(), Object::Integer(32)),
        ]);
        let dictionary = Dictionary(vec![
            (b"Filter".to_vec(), name(b"Standard")),
            (b"V".to_vec(), Object::Integer(5)),
            (b"R".to_vec(), Object::Integer(6)),
            (b"Length".to_vec(), Object::Integer(256)),
            (
                b"CF".to_vec(),
                Object::Dictionary(Dictionary(vec![(
                    b"StdCF".to_vec(),
                    Object::Dictionary(filter),
                )])),
            ),
            (b"StmF".to_vec(), name(b"StdCF")),
            (b"StrF".to_vec(), name(b"StdCF")),
            (b"O".to_vec(), Object::String(o)),
            (b"U".to_vec(), Object::String(u)),
            (b"OE".to_vec(), Object::String(oe.to_vec())),
            (b"UE".to_vec(), Object::String(ue.to_vec())),
            (b"P".to_vec(), Object::Integer(i64::from(p))),
            (b"Perms".to_vec(), Object::String(perms.to_vec())),
            (b"EncryptMetadata".to_vec(), Object::Bool(true)),
        ]);
        Encryptor {
            key,
            random,
            dictionary,
        }
    }

    /// One string's or stream's data, sealed with a fresh IV.
    pub fn encrypt(&mut self, data: &[u8]) -> Vec<u8> {
        let iv: [u8; 16] = self.random.bytes();
        aes::encrypt_pdf(&self.key, &iv, data)
    }

    /// Encrypts every string in an object written outside object streams.
    pub fn encrypt_object(&mut self, object: &mut Object) {
        match object {
            Object::String(bytes) => *bytes = self.encrypt(bytes),
            Object::Array(items) => {
                for item in items {
                    self.encrypt_object(item);
                }
            }
            Object::Dictionary(dictionary) | Object::Stream(dictionary, _) => {
                for (_, value) in dictionary.0.iter_mut() {
                    self.encrypt_object(value);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes256_round_trip_with_user_and_owner_passwords() {
        let encryptor = Encryptor::new("ünïcode", "boss", Permissions::ALL, b"seed");
        let dictionary = encryptor.dictionary.clone();
        let user = Decryptor::open(&dictionary, b"", "ünïcode").unwrap();
        assert!(!user.security.owner);
        let owner = Decryptor::open(&dictionary, b"", "boss").unwrap();
        assert!(owner.security.owner);
        assert_eq!(user.key, owner.key);
        assert_eq!(user.key, encryptor.key.to_vec());
        assert_eq!(
            Decryptor::open(&dictionary, b"", "wrong").err(),
            Some(CryptError::Password)
        );
        let mut e = encryptor;
        let sealed = e.encrypt(b"hello world");
        assert_eq!(user.decrypt_string(5, 0, &sealed), b"hello world");
    }

    #[test]
    fn permissions_bits() {
        assert_eq!(Permissions::ALL.bits(), -4);
        let none = Permissions::from_bits(Permissions::ALL.bits() & !(1 << 2));
        assert!(!none.print && none.copy);
    }
}
