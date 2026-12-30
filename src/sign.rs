//! Native cross-platform Arma 3 BISign v3 PBO signing.
//! Reads Bohemia Interactive `.biprivatekey` files and writes `.bisign` v3 signatures
//! without needing `DSSignFile.exe`, streaming PBO entries with constant memory.

use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use num_bigint::BigUint;
use sha1::{Digest, Sha1};

const PRIVATE_MAGIC: [u8; 8] = [0x07, 0x02, 0x00, 0x00, 0x00, 0x24, 0x00, 0x00];
const PUBLIC_MAGIC: [u8; 8] = [0x06, 0x02, 0x00, 0x00, 0x00, 0x24, 0x00, 0x00];
const MIME_VERS: u32 = 0x5665_7273; // "Vers"
const SHA1_DER_PREFIX: [u8; 16] = [
    0x00, 0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2b, 0x0e, 0x03, 0x02, 0x1a, 0x05, 0x00, 0x04, 0x14,
];

/// Extensions whose data is hashed into `hash3` for BISign v3.
const V3_EXTENSIONS: [&str; 11] = [
    "bikb", "cfg", "ext", "fsm", "h", "hpp", "inc", "sqf", "sqfc", "sqm", "sqs",
];

/// Parsed Bohemia Interactive `.biprivatekey` kept in memory for parallel signing.
#[derive(Clone)]
pub struct PrivateKey {
    authority: String,
    key_bits: u32,
    exponent: BigUint,
    n: BigUint,
    p: BigUint,
    q: BigUint,
    dp: BigUint,
    dq: BigUint,
    qinv: BigUint,
    d: BigUint,
}

impl PrivateKey {
    pub fn load(path: &Path) -> Result<Self, String> {
        let mut reader = BufReader::new(
            File::open(path)
                .map_err(|error| format!("Could not open {}: {error}", path.display()))?,
        );
        Self::from_reader(&mut reader)
            .map_err(|error| format!("Invalid private key {}: {error}", path.display()))
    }

    pub fn authority(&self) -> &str {
        &self.authority
    }

    fn key_bytes(&self) -> usize {
        (self.key_bits / 8) as usize
    }

    pub fn from_reader<R: Read>(reader: &mut R) -> io::Result<Self> {
        let authority_bytes = read_cstring(reader)?;
        let authority = String::from_utf8(authority_bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 key authority"))?;
        if authority.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "empty key authority",
            ));
        }
        let body_len = read_u32(reader)?;
        let mut magic = [0u8; 8];
        reader.read_exact(&mut magic)?;
        if magic != PRIVATE_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected private key header",
            ));
        }
        let mut sig_type = [0u8; 4];
        reader.read_exact(&mut sig_type)?;
        if &sig_type != b"RSA2" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected RSA2 private key",
            ));
        }
        let key_bits = read_u32(reader)?;
        if key_bits < 512 || key_bits % 16 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported RSA key size: {key_bits}"),
            ));
        }
        let expected_len = (key_bits / 16) * 9 + 20;
        if body_len != expected_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected key body length {body_len} (expected {expected_len})"),
            ));
        }
        let full = (key_bits / 8) as usize;
        let half = (key_bits / 16) as usize;
        let exponent = BigUint::from_bytes_le(&read_vec(reader, 4)?);
        let n = BigUint::from_bytes_le(&read_vec(reader, full)?);
        let p = BigUint::from_bytes_le(&read_vec(reader, half)?);
        let q = BigUint::from_bytes_le(&read_vec(reader, half)?);
        let dp = BigUint::from_bytes_le(&read_vec(reader, half)?);
        let dq = BigUint::from_bytes_le(&read_vec(reader, half)?);
        let qinv = BigUint::from_bytes_le(&read_vec(reader, half)?);
        let d = BigUint::from_bytes_le(&read_vec(reader, full)?);
        Ok(Self {
            authority,
            key_bits,
            exponent,
            n,
            p,
            q,
            dp,
            dq,
            qinv,
            d,
        })
    }

    /// Writes the corresponding public `.bikey` payload.
    pub fn write_public_key<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        let full = self.key_bytes();
        writer.write_all(self.authority.as_bytes())?;
        writer.write_all(&[0])?;
        writer.write_all(&(20 + full as u32).to_le_bytes())?;
        writer.write_all(&PUBLIC_MAGIC)?;
        writer.write_all(b"RSA1")?;
        writer.write_all(&self.key_bits.to_le_bytes())?;
        writer.write_all(&to_le_padded(&self.exponent, 4))?;
        writer.write_all(&to_le_padded(&self.n, full))?;
        Ok(())
    }

    /// Signs a PBO file on disk, writing `<pbo>.<authority>.bisign` next to it.
    pub fn sign_pbo(&self, pbo_path: &Path) -> Result<PathBuf, String> {
        let name = pbo_path.file_name().unwrap_or_default().to_string_lossy();
        let (h1, h2, h3) =
            hash_pbo_v3(pbo_path).map_err(|error| format!("Could not read PBO {name}: {error}"))?;
        let full = self.key_bytes();
        let sig1 = self.rsa_sign(&pad_sha1(&h1, full));
        let sig2 = self.rsa_sign(&pad_sha1(&h2, full));
        let sig3 = self.rsa_sign(&pad_sha1(&h3, full));

        let mut bisign_name = pbo_path
            .file_name()
            .ok_or_else(|| format!("{} has no filename", pbo_path.display()))?
            .to_os_string();
        bisign_name.push(format!(".{}.bisign", self.authority));
        let out_path = pbo_path.with_file_name(bisign_name);

        let write = || -> io::Result<()> {
            let mut writer = BufWriter::new(File::create(&out_path)?);
            self.write_public_key(&mut writer)?;
            let len = (full as u32).to_le_bytes();
            writer.write_all(&len)?;
            writer.write_all(&to_le_padded(&sig1, full))?;
            writer.write_all(&3u32.to_le_bytes())?;
            writer.write_all(&len)?;
            writer.write_all(&to_le_padded(&sig2, full))?;
            writer.write_all(&len)?;
            writer.write_all(&to_le_padded(&sig3, full))?;
            writer.flush()
        };
        write().map_err(|error| format!("Could not write signature for {name}: {error}"))?;
        Ok(out_path)
    }

    fn rsa_sign(&self, message: &BigUint) -> BigUint {
        if self.p > BigUint::ZERO && self.q > BigUint::ZERO && self.qinv > BigUint::ZERO {
            let m1 = (message % &self.p).modpow(&self.dp, &self.p);
            let m2 = (message % &self.q).modpow(&self.dq, &self.q);
            let m2_mod_p = &m2 % &self.p;
            let diff = if m1 >= m2_mod_p {
                m1 - m2_mod_p
            } else {
                (&self.p - m2_mod_p) + m1
            };
            let h = (&self.qinv * diff) % &self.p;
            let candidate = m2 + h * &self.q;
            if candidate < self.n {
                return candidate;
            }
        }
        message.modpow(&self.d, &self.n)
    }
}

/// Checks that `signature` belongs to `pbo`, the way the game does when a player joins.
/// Returns the public key it was made with, in `.bikey` layout.
pub fn verify_pbo(pbo: &Path, signature: &Path) -> Result<Vec<u8>, String> {
    let name = signature.file_name().unwrap_or_default().to_string_lossy();
    let bytes = std::fs::read(signature).map_err(|error| format!("{name}: {error}"))?;
    let (key, numbers) = parse_signature(&bytes)
        .map_err(|error| format!("{name} is not a valid signature: {error}"))?;
    let (h1, h2, h3) =
        hash_pbo_v3(pbo).map_err(|error| format!("Could not read the PBO of {name}: {error}"))?;
    let matches = |signed: &BigUint, hash: &[u8; 20]| {
        signed.modpow(&numbers.exponent, &numbers.n) == pad_sha1(hash, numbers.full)
    };
    // The third hash of version 2 covers other file types; its first two are the same.
    let ok = matches(&numbers.sigs[0], &h1)
        && matches(&numbers.sigs[1], &h2)
        && (numbers.version != 3 || matches(&numbers.sigs[2], &h3));
    if ok {
        Ok(key)
    } else {
        Err(format!("{name} does not match its PBO"))
    }
}

struct SignatureNumbers {
    exponent: BigUint,
    n: BigUint,
    full: usize,
    version: u32,
    sigs: [BigUint; 3],
}

fn parse_signature(bytes: &[u8]) -> io::Result<(Vec<u8>, SignatureNumbers)> {
    let invalid = |text: &str| io::Error::new(io::ErrorKind::InvalidData, text.to_owned());
    let mut reader = io::Cursor::new(bytes);
    read_cstring(&mut reader)?;
    let body = read_u32(&mut reader)?;
    if read_vec(&mut reader, 8)? != PUBLIC_MAGIC || read_vec(&mut reader, 4)? != b"RSA1" {
        return Err(invalid("unexpected key header"));
    }
    let bits = read_u32(&mut reader)?;
    if !(512..=16384).contains(&bits) || bits % 16 != 0 || body != 20 + bits / 8 {
        return Err(invalid("unexpected key size"));
    }
    let full = (bits / 8) as usize;
    let exponent = BigUint::from_bytes_le(&read_vec(&mut reader, 4)?);
    let n = BigUint::from_bytes_le(&read_vec(&mut reader, full)?);
    if n == BigUint::ZERO {
        return Err(invalid("empty key"));
    }
    let key = bytes[..reader.position() as usize].to_vec();
    let block = |reader: &mut io::Cursor<&[u8]>| -> io::Result<BigUint> {
        if read_u32(reader)? as usize != full {
            return Err(invalid("unexpected signature size"));
        }
        Ok(BigUint::from_bytes_le(&read_vec(reader, full)?))
    };
    let first = block(&mut reader)?;
    let version = read_u32(&mut reader)?;
    let sigs = [first, block(&mut reader)?, block(&mut reader)?];
    Ok((
        key,
        SignatureNumbers {
            exponent,
            n,
            full,
            version,
            sigs,
        },
    ))
}

struct Entry {
    filename: Vec<u8>,
    size: u32,
}

fn hash_pbo_v3(path: &Path) -> io::Result<([u8; 20], [u8; 20], [u8; 20])> {
    let file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut reader = BufReader::with_capacity(64 * 1024, file);

    let mut entries = Vec::new();
    let mut prefix: Option<Vec<u8>> = None;

    loop {
        let filename = read_cstring(&mut reader)?;
        let mime = read_u32(&mut reader)?;
        let _original = read_u32(&mut reader)?;
        let _reserved = read_u32(&mut reader)?;
        let _timestamp = read_u32(&mut reader)?;
        let size = read_u32(&mut reader)?;

        if filename.is_empty() && mime == MIME_VERS {
            loop {
                let key = read_cstring(&mut reader)?;
                if key.is_empty() {
                    break;
                }
                let value = read_cstring(&mut reader)?;
                if key.eq_ignore_ascii_case(b"prefix") {
                    prefix = Some(value);
                }
            }
            continue;
        }
        if filename.is_empty() {
            break;
        }
        entries.push(Entry { filename, size });
    }

    let blob_start = reader.stream_position()?;
    let total_data: u64 = entries.iter().map(|entry| u64::from(entry.size)).sum();
    let blob_end = blob_start
        .checked_add(total_data)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "PBO size overflow"))?;
    if blob_end > file_len {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "PBO data is truncated",
        ));
    }

    // Stream selected v3 entries for hash3 while positioned at blob_start.
    let mut file_hasher = Sha1::new();
    let mut hashed_any = false;
    let mut buf = [0u8; 64 * 1024];
    for entry in &entries {
        if entry.size != 0 && should_hash_v3(&entry.filename) {
            let mut remaining = entry.size as usize;
            while remaining > 0 {
                let chunk = remaining.min(buf.len());
                reader.read_exact(&mut buf[..chunk])?;
                file_hasher.update(&buf[..chunk]);
                remaining -= chunk;
            }
            hashed_any = true;
        } else if entry.size != 0 {
            reader.seek(SeekFrom::Current(i64::from(entry.size)))?;
        }
    }
    if !hashed_any {
        file_hasher.update(b"gnihton");
    }
    let file_hash: [u8; 20] = file_hasher.finalize().into();

    // Read trailing PBO checksum if present and non-zero, otherwise compute SHA-1 of 0..blob_end.
    let mut hash1 = [0u8; 20];
    let mut have_checksum = false;
    if file_len >= blob_end + 21 {
        let mut sep = [0u8; 1];
        reader.read_exact(&mut sep)?;
        if sep[0] == 0 {
            reader.read_exact(&mut hash1)?;
            have_checksum = hash1.iter().any(|&byte| byte != 0);
        }
    }
    if !have_checksum {
        reader.seek(SeekFrom::Start(0))?;
        let mut pbo_hasher = Sha1::new();
        let mut remaining = blob_end;
        while remaining > 0 {
            let chunk = (remaining as usize).min(buf.len());
            reader.read_exact(&mut buf[..chunk])?;
            pbo_hasher.update(&buf[..chunk]);
            remaining -= chunk as u64;
        }
        hash1 = pbo_hasher.finalize().into();
    }

    let name_hash = hash_filenames(&entries);
    let hash2 = finish_hash(&hash1, &name_hash, prefix.as_deref());
    let hash3 = finish_hash(&file_hash, &name_hash, prefix.as_deref());

    Ok((hash1, hash2, hash3))
}

fn hash_filenames(entries: &[Entry]) -> [u8; 20] {
    let mut names: Vec<Vec<u8>> = entries
        .iter()
        .filter(|entry| entry.size != 0)
        .map(|entry| {
            entry
                .filename
                .iter()
                .map(|&byte| match byte {
                    b'/' => b'\\',
                    other => other.to_ascii_lowercase(),
                })
                .collect()
        })
        .collect();
    names.sort_unstable();
    let mut hasher = Sha1::new();
    for name in names {
        hasher.update(name);
    }
    hasher.finalize().into()
}

fn finish_hash(first: &[u8; 20], name_hash: &[u8; 20], prefix: Option<&[u8]>) -> [u8; 20] {
    let mut hasher = Sha1::new();
    hasher.update(first);
    hasher.update(name_hash);
    if let Some(prefix) = prefix
        && !prefix.is_empty()
    {
        hasher.update(prefix);
        if !prefix.ends_with(b"\\") {
            hasher.update(b"\\");
        }
    }
    hasher.finalize().into()
}

fn should_hash_v3(filename: &[u8]) -> bool {
    let base = match filename.iter().rposition(|&b| b == b'\\' || b == b'/') {
        Some(pos) => &filename[pos + 1..],
        None => filename,
    };
    let Some(dot) = base.iter().rposition(|&b| b == b'.') else {
        return false;
    };
    let ext = &base[dot + 1..];
    V3_EXTENSIONS
        .iter()
        .any(|wanted| ext.eq_ignore_ascii_case(wanted.as_bytes()))
}

fn pad_sha1(hash: &[u8; 20], key_bytes: usize) -> BigUint {
    let mut padded = Vec::with_capacity(key_bytes);
    padded.extend_from_slice(&[0x00, 0x01]);
    padded.resize(key_bytes - 36, 0xff);
    padded.extend_from_slice(&SHA1_DER_PREFIX);
    padded.extend_from_slice(hash);
    BigUint::from_bytes_be(&padded)
}

fn to_le_padded(value: &BigUint, len: usize) -> Vec<u8> {
    let mut bytes = value.to_bytes_le();
    bytes.resize(len, 0);
    bytes
}

fn read_u32<R: Read>(reader: &mut R) -> io::Result<u32> {
    let mut buf = [0u8; 4];
    reader.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

fn read_vec<R: Read>(reader: &mut R, len: usize) -> io::Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(buf)
}

fn read_cstring<R: Read>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        reader.read_exact(&mut byte)?;
        if byte[0] == 0 {
            return Ok(out);
        }
        out.push(byte[0]);
    }
}
