//! Qishui encrypted MP4 audio decryptor.
//!
//! Faithful port of the original Electron `qishui-audio-decryptor` bundle:
//! `decrypt-utils.js`, `mp4-box.js` and `track-decryptor.js`. Qishui streams
//! arrive as fragmented MP4 audio whose `mdat` samples are AES-128-CTR
//! encrypted with per-sample IVs stored in the `senc` box. The content key is
//! passed alongside the stream URL as the `spade_a` / `play_auth` token and
//! is de-obfuscated with the bundled "spade" scheme. Decrypting the samples
//! in place and rewriting `enca` to `mp4a` recovers a playable `.m4a`, or the
//! FLAC metadata + samples are concatenated into a `.flac` file.

#![allow(dead_code)]

use anyhow::{anyhow, bail, Context, Result};
use aes::cipher::{KeyIvInit, StreamCipher};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

/// AES-128 in CTR mode, the exact primitive behind the original
/// `crypto.createDecipheriv('aes-128-ctr', key, iv)`.
type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;

/// Port of `decodeBase36` in `decrypt-utils.js`.
fn decode_base36(char_code: u8) -> u32 {
    if (48..=57).contains(&char_code) {
        return (char_code - 48) as u32;
    }
    if (97..=122).contains(&char_code) {
        return (char_code - 97 + 10) as u32;
    }
    0xff
}

/// Port of `decryptSpadeInner` in `decrypt-utils.js`. Applies the rolling XOR
/// against a `0xfa 0x55` prefixed working buffer.
fn decrypt_spade_inner(spade_key: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(spade_key.len());
    for (index, &byte) in spade_key.iter().enumerate() {
        let prev = if index == 0 {
            0xfa
        } else if index == 1 {
            0x55
        } else {
            spade_key[index - 2]
        };
        let mut value = (byte ^ prev) as i32 - (index.count_ones() as i32) - 21;
        while value < 0 {
            value += 0xff;
        }
        result.push((value & 0xff) as u8);
    }
    result
}

/// `Buffer.subarray` semantics (negative indexes count from the end).
fn js_subarray(data: &[u8], start: i64, end: i64) -> &[u8] {
    let len = data.len() as i64;
    let resolve = |index: i64| -> usize {
        if index < 0 {
            (len + index).clamp(0, len) as usize
        } else {
            index.min(len) as usize
        }
    };
    let from = resolve(start);
    let to = resolve(end);
    if to <= from {
        &data[from..from]
    } else {
        &data[from..to]
    }
}

/// Port of `decryptSpadeA` in `decrypt-utils.js`: base64 decode, strip the
/// padding suffix, de-obfuscate, then drop the skip bytes and truncate to the
/// message length. Returns `None` on any malformed input, mirroring the JS
/// empty-string sentinel.
pub fn decrypt_spade_a(spade_a: &str) -> Option<String> {
    let spade_key_bytes = BASE64.decode(spade_a).ok()?;
    if spade_key_bytes.len() < 3 {
        return None;
    }
    let len = spade_key_bytes.len() as i64;
    let padding_length =
        (spade_key_bytes[0] ^ spade_key_bytes[1] ^ spade_key_bytes[2]) as i64 - 48;
    if len < padding_length + 2 {
        return None;
    }
    let inner_input = js_subarray(&spade_key_bytes, 1, len - padding_length);
    let temp_buffer = decrypt_spade_inner(inner_input);
    if temp_buffer.is_empty() {
        return None;
    }
    let skip_bytes = decode_base36(temp_buffer[0]) as i64;
    let decoded_message_length = len - padding_length - 2;
    let end_index = 1 + decoded_message_length - skip_bytes;
    if end_index > temp_buffer.len() as i64 {
        return None;
    }
    let message = js_subarray(&temp_buffer, 1, end_index);
    Some(String::from_utf8_lossy(message).into_owned())
}

/// Port of `resolveKey` in `track-decryptor.js`. A pure-hex `spade_a` is the
/// key itself; anything else is the obfuscated form and needs `decryptSpadeA`
/// first. AES-128-CTR requires a 16-byte (32 hex char) key.
pub fn resolve_key(spade_a: &str) -> Result<Vec<u8>> {
    if spade_a.is_empty() {
        bail!("spade_a is required for decryption.");
    }
    let key_hex = if spade_a.bytes().all(|b| b.is_ascii_hexdigit()) {
        spade_a.to_string()
    } else {
        decrypt_spade_a(spade_a)
            .ok_or_else(|| anyhow!("Failed to resolve decryption key from spade_a."))?
    };
    if key_hex.is_empty() {
        bail!("Failed to resolve decryption key from spade_a.");
    }
    let key = hex::decode(&key_hex).context("spade_a key is not valid hex")?;
    if key.len() != 16 {
        bail!("spade_a key must be 16 bytes, got {}", key.len());
    }
    Ok(key)
}

/// Port of `aesCtrDecrypt` in `decrypt-utils.js`. CTR mode is symmetric, so
/// the same routine encrypts and decrypts.
pub fn aes_ctr_decrypt(key: &[u8], iv: &[u8; 16], encrypted: &[u8]) -> Result<Vec<u8>> {
    if key.len() != 16 {
        bail!("AES-128-CTR key must be 16 bytes, got {}", key.len());
    }
    let mut cipher = Aes128Ctr::new_from_slices(key, iv)
        .map_err(|_| anyhow!("invalid AES-128-CTR key/iv length"))?;
    let mut out = encrypted.to_vec();
    cipher.apply_keystream(&mut out);
    Ok(out)
}

/// Port of `parseStsz` in `decrypt-utils.js`. `data` is the box payload
/// starting at the `stsz` full-box version/flags.
fn parse_stsz(data: &[u8]) -> Result<Vec<u32>> {
    if data.len() < 12 {
        bail!("stsz box payload too short ({} bytes)", data.len());
    }
    let sample_size = u32::from_be_bytes(data[4..8].try_into().unwrap());
    let count = u32::from_be_bytes(data[8..12].try_into().unwrap()) as usize;
    if sample_size != 0 {
        // Defensive bound: the JS port would allocate `count` entries even
        // for a corrupt table; keep a corrupt stream from exhausting memory.
        if count > 16_000_000 {
            bail!("stsz sample count {count} is unreasonably large");
        }
        return Ok(vec![sample_size; count]);
    }
    let need = 12 + count.saturating_mul(4);
    if data.len() < need {
        bail!("stsz table truncated: need {need} bytes, have {}", data.len());
    }
    let mut sizes = Vec::with_capacity(count);
    for index in 0..count {
        let base = 12 + index * 4;
        sizes.push(u32::from_be_bytes(data[base..base + 4].try_into().unwrap()));
    }
    Ok(sizes)
}

/// Port of `parseSenc` in `decrypt-utils.js`: each entry contributes the low
/// 8 bytes of a 16-byte IV, zero-padded in front. `data` is the box payload
/// starting at the `senc` full-box version/flags.
fn parse_senc(data: &[u8]) -> Result<Vec<[u8; 16]>> {
    if data.len() < 8 {
        bail!("senc box payload too short ({} bytes)", data.len());
    }
    let count = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
    let need = 8 + count.saturating_mul(8);
    if data.len() < need {
        bail!("senc table truncated: need {need} bytes, have {}", data.len());
    }
    let mut ivs = Vec::with_capacity(count);
    for index in 0..count {
        let mut iv = [0u8; 16];
        let base = 8 + index * 8;
        iv[..8].copy_from_slice(&data[base..base + 8]);
        ivs.push(iv);
    }
    Ok(ivs)
}

/// Port of `scanForFlacMetadata` in `decrypt-utils.js`: locate the `dfLa`
/// marker inside the `stsd` payload and return the box contents after it.
fn scan_for_flac_metadata(stsd_data: &[u8]) -> Vec<u8> {
    let marker = [0x64, 0x66, 0x4c, 0x61]; // "dfLa"
    let Some(index) = stsd_data
        .windows(marker.len())
        .position(|window| window == marker.as_slice())
    else {
        return Vec::new();
    };
    if index < 4 {
        return Vec::new();
    }
    let box_size = u32::from_be_bytes(stsd_data[index - 4..index].try_into().unwrap()) as usize;
    let content_start = index + 4;
    let content_end = (index - 4 + box_size).min(stsd_data.len());
    if content_end <= content_start {
        return Vec::new();
    }
    stsd_data[content_start..content_end].to_vec()
}

/// Port of `replaceEncaWithMp4a` in `decrypt-utils.js`: overwrite the first
/// `enca` sample-entry type within `[search_start, search_end)` with `mp4a`.
fn replace_enca_with_mp4a(buffer: &mut [u8], search_start: usize, search_end: usize) {
    let end = search_end.min(buffer.len());
    let Some(start) = buffer[..end]
        .windows(4)
        .position(|window| window == b"enca".as_slice())
        .filter(|position| *position >= search_start)
    else {
        return;
    };
    buffer[start..start + 4].copy_from_slice(b"mp4a");
}

/// Port of `Mp4Box` from `mp4-box.js`.
#[derive(Clone, Debug)]
struct Mp4Box {
    size: usize,
    offset: usize,
    data: Vec<u8>,
}

impl Mp4Box {
    fn empty() -> Self {
        Self {
            size: 0,
            offset: 0,
            data: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Port of `Mp4Box.fromBuffer`: malformed or truncated boxes clamp to the
    /// buffer end, exactly like the JS bounds checks.
    fn from_buffer(buffer: &[u8], offset: usize) -> Mp4Box {
        if offset + 8 > buffer.len() {
            return Mp4Box::empty();
        }
        let size = u32::from_be_bytes(buffer[offset..offset + 4].try_into().unwrap()) as usize;
        let end = if size >= 8 && offset + size <= buffer.len() {
            offset + size
        } else {
            buffer.len()
        };
        Mp4Box {
            size: end - offset,
            offset,
            data: buffer[offset + 8..end].to_vec(),
        }
    }

    /// Port of `Mp4Box.findBox`: linear top-level scan between `offset` and
    /// `end`, stopping at the first undersized box.
    fn find_box(buffer: &[u8], box_type: &str, offset: usize, end: usize) -> Mp4Box {
        let mut position = offset;
        while position < end {
            if position + 8 > end {
                break;
            }
            let size =
                u32::from_be_bytes(buffer[position..position + 4].try_into().unwrap()) as usize;
            if size < 8 || position + size > end {
                break;
            }
            if &buffer[position + 4..position + 8] == box_type.as_bytes() {
                return Mp4Box::from_buffer(buffer, position);
            }
            position += size;
        }
        Mp4Box::empty()
    }
}

/// One decrypted audio stream, mirroring the JS `TrackDecryptor.decrypt`
/// return value (minus the display file name, which the caller derives from
/// track metadata).
#[derive(Clone, Debug)]
pub struct DecryptedAudio {
    pub buffer: Vec<u8>,
    pub extension: String,
    pub is_flac: bool,
    pub sample_count: usize,
    pub chunk_count: u32,
}

impl DecryptedAudio {
    /// MIME type the original serves for this payload.
    pub fn content_type(&self) -> &'static str {
        if self.is_flac {
            "audio/flac"
        } else {
            "audio/mp4"
        }
    }
}

/// Port of `decryptSampleList` in `track-decryptor.js`.
fn decrypt_sample_list(
    file_buffer: &[u8],
    key: &[u8],
    sample_sizes: &[u32],
    ivs: &[[u8; 16]],
    mdat_offset: usize,
) -> Result<Vec<Vec<u8>>> {
    let mut decrypted = Vec::with_capacity(sample_sizes.len());
    let mut sample_offset = mdat_offset + 8;
    for (index, &size) in sample_sizes.iter().enumerate() {
        let iv = ivs
            .get(index)
            .ok_or_else(|| anyhow!("Missing IV for sample {index}."))?;
        // The JS port slices with `Buffer.subarray`, which clamps to the end
        // of the file instead of failing; keep that behaviour.
        let start = sample_offset.min(file_buffer.len());
        let end = sample_offset
            .saturating_add(size as usize)
            .min(file_buffer.len());
        let slice = if end > start {
            &file_buffer[start..end]
        } else {
            &[]
        };
        decrypted.push(aes_ctr_decrypt(key, iv, slice)?);
        sample_offset = sample_offset.saturating_add(size as usize);
    }
    Ok(decrypted)
}

/// Port of `buildFlacFile` in `track-decryptor.js`: prepend the `fLaC`
/// signature to the `dfLa` metadata body and the decrypted samples.
fn build_flac_file(flac_metadata: &[u8], decrypted_samples: &[Vec<u8>]) -> Vec<u8> {
    let mut output = b"fLaC".to_vec();
    if flac_metadata.len() > 4 {
        output.extend_from_slice(&flac_metadata[4..]);
    } else {
        output.extend_from_slice(flac_metadata);
    }
    for sample in decrypted_samples {
        output.extend_from_slice(sample);
    }
    output
}

/// Port of `buildM4aFile` in `track-decryptor.js`: copy the encrypted file,
/// overwrite `mdat` sample data in place and rename `enca` to `mp4a`.
fn build_m4a_file(
    file_buffer: &[u8],
    decrypted_samples: &[Vec<u8>],
    mdat: &Mp4Box,
    stsd: &Mp4Box,
) -> Vec<u8> {
    let mut output = file_buffer.to_vec();
    let mut write_pointer = mdat.offset + 8;
    for sample in decrypted_samples {
        let end = (write_pointer + sample.len()).min(output.len());
        let take = end - write_pointer;
        output[write_pointer..end].copy_from_slice(&sample[..take]);
        write_pointer = end;
    }
    replace_enca_with_mp4a(&mut output, stsd.offset, stsd.offset + stsd.size);
    output
}

/// Port of `sanitizeFilenamePart` in `decrypt-utils.js`.
fn sanitize_filename_part(value: &str, fallback: &str) -> String {
    let source = if value.is_empty() { fallback } else { value };
    let sanitized: String = source
        .chars()
        .map(|ch| {
            if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Port of `TrackDecryptor.createFileName` in `track-decryptor.js`.
pub fn create_file_name(title: &str, artist: &str, extension: &str) -> String {
    format!(
        "{} - {}{}",
        sanitize_filename_part(title, "track"),
        sanitize_filename_part(artist, "unknown"),
        extension
    )
}

/// Port of `TrackDecryptor.decrypt` in `track-decryptor.js`.
pub fn decrypt_track(encrypted_buffer: &[u8], spade_a: &str) -> Result<DecryptedAudio> {
    if encrypted_buffer.is_empty() {
        bail!("encryptedBuffer must be a non-empty buffer.");
    }
    let key = resolve_key(spade_a)?;

    let moov = Mp4Box::find_box(encrypted_buffer, "moov", 0, encrypted_buffer.len());
    if moov.is_empty() {
        bail!("Decrypt failed: 'moov' atom not found.");
    }
    let moov_start = moov.offset + 8;
    let moov_end = moov.offset + moov.size;
    let trak = Mp4Box::find_box(encrypted_buffer, "trak", moov_start, moov_end);
    let mdia = Mp4Box::find_box(encrypted_buffer, "mdia", trak.offset + 8, trak.offset + trak.size);
    let minf = Mp4Box::find_box(encrypted_buffer, "minf", mdia.offset + 8, mdia.offset + mdia.size);
    let stbl = Mp4Box::find_box(encrypted_buffer, "stbl", minf.offset + 8, minf.offset + minf.size);
    let stbl_start = stbl.offset + 8;
    let stbl_end = stbl.offset + stbl.size;
    let stsd = Mp4Box::find_box(encrypted_buffer, "stsd", stbl_start, stbl_end);
    let stsz = Mp4Box::find_box(encrypted_buffer, "stsz", stbl_start, stbl_end);
    let stco = Mp4Box::find_box(encrypted_buffer, "stco", stbl_start, stbl_end);
    if stsd.is_empty() || stsz.is_empty() || stco.is_empty() {
        bail!("Decrypt failed: incomplete sample table ('stsd'/'stsz'/'stco').");
    }

    let mut senc = Mp4Box::find_box(encrypted_buffer, "senc", moov_start, moov_end);
    if senc.is_empty() {
        senc = Mp4Box::find_box(encrypted_buffer, "senc", stbl_start, stbl_end);
    }
    if senc.is_empty() {
        bail!("Decrypt failed: 'senc' atom not found.");
    }

    let mdat = Mp4Box::find_box(encrypted_buffer, "mdat", 0, encrypted_buffer.len());
    if mdat.is_empty() {
        bail!("Decrypt failed: 'mdat' atom not found.");
    }

    let flac_metadata = scan_for_flac_metadata(&stsd.data);
    let is_flac = !flac_metadata.is_empty();

    // The original also parses the `stsc` run-length table but never consumes
    // the entries (they are passed to and ignored by `decryptSampleList`);
    // the port intentionally skips that dead read.
    let sample_sizes = parse_stsz(&stsz.data)?;
    if stco.data.len() < 8 {
        bail!("Decrypt failed: 'stco' atom payload too short.");
    }
    let chunk_count = u32::from_be_bytes(stco.data[4..8].try_into().unwrap());
    let ivs = parse_senc(&senc.data)?;

    if sample_sizes.len() != ivs.len() {
        bail!(
            "Decrypt failed: sample count {} does not match iv count {}.",
            sample_sizes.len(),
            ivs.len()
        );
    }

    let decrypted_samples =
        decrypt_sample_list(encrypted_buffer, &key, &sample_sizes, &ivs, mdat.offset)?;

    let buffer = if is_flac {
        build_flac_file(&flac_metadata, &decrypted_samples)
    } else {
        build_m4a_file(encrypted_buffer, &decrypted_samples, &mdat, &stsd)
    };
    let extension = if is_flac { ".flac" } else { ".m4a" }.to_string();

    Ok(DecryptedAudio {
        buffer,
        extension,
        is_flac,
        sample_count: sample_sizes.len(),
        chunk_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact port of the JS `bitCount`-based spade de-obfuscation.
    fn spade_inner(bytes: &[u8]) -> Vec<u8> {
        decrypt_spade_inner(bytes)
    }

    #[test]
    fn spade_inner_matches_reference_js() {
        // Reference computed with the original `decryptSpadeInner` JS on
        // inputs [0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37].
        let out = spade_inner(b"01234567");
        assert_eq!(
            out,
            vec![0xb5, 0x4e, 0xeb, 0xea, 0xef, 0xee, 0xea, 0xe9]
        );
    }

    #[test]
    fn aes_ctr_matches_nist_vector() {
        // NIST F.5.1 CTR-AES128.Encrypt.
        let key = hex::decode("2b7e151628aed2a6abf7158809cf4f3c").unwrap();
        let iv: [u8; 16] = hex::decode("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff")
            .unwrap()
            .try_into()
            .unwrap();
        let plain = hex::decode(
            "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51",
        )
        .unwrap();
        let cipher = hex::decode(
            "874d6191b620e3261bef6864990db6ce9806f66b7970fdff8617187bb9fffdff",
        )
        .unwrap();
        let out = aes_ctr_decrypt(&key, &iv, &plain).unwrap();
        assert_eq!(out, cipher);
        // CTR is symmetric; decrypting the ciphertext restores the block.
        let round = aes_ctr_decrypt(&key, &iv, &out).unwrap();
        assert_eq!(round, plain);
    }

    #[test]
    fn resolve_key_accepts_raw_hex() {
        let hex_key = "00112233445566778899aabbccddeeff";
        let key = resolve_key(hex_key).unwrap();
        assert_eq!(hex::encode(&key), hex_key);
    }

    #[test]
    fn resolve_key_rejects_bad_spade() {
        assert!(resolve_key("").is_err());
        // Non-hex input that cannot be de-obfuscated.
        assert!(resolve_key("not-a-real-spade-token").is_err());
    }

    #[test]
    fn parse_stsz_uniform_and_table() {
        // Uniform sample size: version/flags + sample_size=64 + count=3.
        let uniform: [u8; 12] = [0, 0, 0, 0, 0, 0, 0, 64, 0, 0, 0, 3];
        assert_eq!(parse_stsz(&uniform).unwrap(), vec![64, 64, 64]);

        // Explicit table: sample_size=0, count=2, sizes [7, 9].
        let table: [u8; 20] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 7, 0, 0, 0, 9];
        assert_eq!(parse_stsz(&table).unwrap(), vec![7, 9]);
    }

    #[test]
    fn parse_senc_pads_ivs() {
        // version/flags + count=2 + two 8-byte IV halves.
        let mut data: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 2];
        data.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        data.extend_from_slice(&[9, 10, 11, 12, 13, 14, 15, 16]);
        let ivs = parse_senc(&data).unwrap();
        assert_eq!(ivs.len(), 2);
        assert_eq!(&ivs[0][..8], &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(&ivs[0][8..], &[0u8; 8]);
        assert_eq!(&ivs[1][..8], &[9, 10, 11, 12, 13, 14, 15, 16]);
    }

    fn push_box(out: &mut Vec<u8>, name: &[u8; 4], payload: &[u8]) {
        out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(payload);
    }

    /// Builds the smallest `moov`/`mdat` pair the decryptor can walk, with
    /// the same AES-128-CTR primitive encrypting the samples, so the port
    /// round-trips through `decrypt_track`. When `flac` is set the `stsd`
    /// carries a `dfLa` box so the FLAC rebuild path runs instead.
    fn build_fixture(
        key: &[u8; 16],
        ivs: &[[u8; 16]],
        samples: &[&[u8]],
        flac: Option<&[u8]>,
    ) -> Vec<u8> {
        // ftyp.
        let mut out = Vec::new();
        push_box(&mut out, b"ftyp", b"M4A \x00\x00\x00\x00M4A mp42");

        // stsd with an `enca` sample entry (carrying `dfLa` for FLAC).
        let mut stsd_payload: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 1];
        let mut enca_payload = vec![0u8; 28];
        if let Some(meta) = flac {
            push_box(&mut enca_payload, b"dfLa", meta);
        }
        push_box(&mut stsd_payload, b"enca", &enca_payload);

        // stsz with an explicit sample-size table.
        let mut stsz_payload: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 0];
        stsz_payload.extend_from_slice(&(samples.len() as u32).to_be_bytes());
        for sample in samples {
            stsz_payload.extend_from_slice(&(sample.len() as u32).to_be_bytes());
        }

        // stco with one chunk.
        let mut stco_payload: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stco_payload.extend_from_slice(&0u32.to_be_bytes());

        // senc with the per-sample IV halves.
        let mut senc_payload: Vec<u8> = vec![0, 0, 0, 0];
        senc_payload.extend_from_slice(&(ivs.len() as u32).to_be_bytes());
        for iv in ivs {
            senc_payload.extend_from_slice(&iv[..8]);
        }

        // Nest stbl inside minf/mdia/trak/moov like a real file.
        let mut stbl = Vec::new();
        push_box(&mut stbl, b"stsd", &stsd_payload);
        push_box(&mut stbl, b"stsz", &stsz_payload);
        push_box(&mut stbl, b"stco", &stco_payload);
        let mut minf = Vec::new();
        push_box(&mut minf, b"stbl", &stbl);
        let mut mdia = Vec::new();
        push_box(&mut mdia, b"minf", &minf);
        let mut trak = Vec::new();
        push_box(&mut trak, b"mdia", &mdia);
        let mut moov = Vec::new();
        push_box(&mut moov, b"trak", &trak);
        push_box(&mut moov, b"senc", &senc_payload);
        push_box(&mut out, b"moov", &moov);

        // mdat with the encrypted samples back to back.
        let mut mdat_payload = Vec::new();
        for (index, sample) in samples.iter().enumerate() {
            let cipher =
                aes_ctr_decrypt(key, &ivs[index], sample).expect("fixture encryption");
            mdat_payload.extend_from_slice(&cipher);
        }
        push_box(&mut out, b"mdat", &mdat_payload);
        out
    }

    #[test]
    fn decrypt_track_recovers_plaintext_samples() {
        let key: [u8; 16] = hex::decode("00112233445566778899aabbccddeeff")
            .unwrap()
            .try_into()
            .unwrap();
        let iv1: [u8; 16] = hex::decode("f0f1f2f3f4f5f6f70000000000000000")
            .unwrap()
            .try_into()
            .unwrap();
        let iv2: [u8; 16] = hex::decode("10203040506070800000000000000000")
            .unwrap()
            .try_into()
            .unwrap();
        let samples: [&[u8]; 2] = [b"hello qishui world!", &[0xabu8; 37]];
        let fixture = build_fixture(&key, &[iv1, iv2], &samples, None);

        let result = decrypt_track(&fixture, "00112233445566778899aabbccddeeff").unwrap();
        assert_eq!(result.extension, ".m4a");
        assert!(!result.is_flac);
        assert_eq!(result.sample_count, 2);
        assert_eq!(result.chunk_count, 1);
        // The whole rewritten MP4 must contain both plaintext samples and the
        // `enca` -> `mp4a` rename.
        let mut window = result.buffer.windows(samples[0].len());
        assert!(window.any(|w| w == samples[0]));
        let mut window = result.buffer.windows(samples[1].len());
        assert!(window.any(|w| w == samples[1]));
        assert!(result
            .buffer
            .windows(4)
            .any(|w| w == b"mp4a".as_slice()));
        assert!(!result
            .buffer
            .windows(4)
            .any(|w| w == b"enca".as_slice()));
    }

    #[test]
    fn decrypt_track_rejects_missing_atoms() {
        assert!(decrypt_track(&[], "00112233445566778899aabbccddeeff").is_err());
        // moov exists but senc/mdat do not.
        let mut moov_only = Vec::new();
        push_box(&mut moov_only, b"moov", b"");
        assert!(decrypt_track(&moov_only, "00112233445566778899aabbccddeeff").is_err());
    }

    #[test]
    fn decrypt_track_builds_flac_when_dfla_present() {
        let key: [u8; 16] = hex::decode("00112233445566778899aabbccddeeff")
            .unwrap()
            .try_into()
            .unwrap();
        let iv1: [u8; 16] = hex::decode("f0f1f2f3f4f5f6f70000000000000000")
            .unwrap()
            .try_into()
            .unwrap();
        let iv2: [u8; 16] = hex::decode("10203040506070800000000000000000")
            .unwrap()
            .try_into()
            .unwrap();
        // FLAC "application" metadata block header + body.
        let dfla_body: [u8; 8] = [0x02, 0x00, 0x00, 0x04, b'm', b'e', b't', b'a'];
        let samples: [&[u8]; 2] = [b"flac frame one ", b"flac frame two!"];
        let fixture = build_fixture(&key, &[iv1, iv2], &samples, Some(&dfla_body));

        let result = decrypt_track(&fixture, "00112233445566778899aabbccddeeff").unwrap();
        assert_eq!(result.extension, ".flac");
        assert!(result.is_flac);
        assert_eq!(result.content_type(), "audio/flac");
        // "fLaC" + dfLa payload after its marker + both plaintext samples.
        let mut expected = b"fLaC".to_vec();
        expected.extend_from_slice(&dfla_body[4..]);
        expected.extend_from_slice(samples[0]);
        expected.extend_from_slice(samples[1]);
        assert_eq!(result.buffer, expected);
    }

    /// Verifies the spade de-obfuscation against a token built with the exact
    /// inverse of the JS scheme, so both directions are pinned.
    #[test]
    fn decrypt_spade_a_roundtrip() {
        // `decryptSpade` layout: [b0] + innerInput + [pad; padding], where
        // b0 ^ innerInput[0] ^ innerInput[1] == 48 + padding. The decrypted
        // inner buffer is [skip_marker] + message + trailing bytes.
        let message = b"0123456789abcdeffedcba9876543210"; // 32-char hex key
        let padding = 3usize;
        let mut inner = vec![b'2']; // base36 skip value 2
        inner.extend_from_slice(message);
        inner.extend_from_slice(&[0u8; 2]);

        // Obfuscate with the exact inverse of decryptSpadeInner: the working
        // buffer chains the obfuscated bytes (0xfa/0x55 prefix), and the
        // preimage mirrors the JS `while (value < 0) value += 0xff` wrap.
        let mut obfuscated = Vec::with_capacity(inner.len());
        for (index, &plain) in inner.iter().enumerate() {
            let prev = if index == 0 {
                0xfa
            } else if index == 1 {
                0x55
            } else {
                obfuscated[index - 2]
            };
            let value = plain as i32 + (index.count_ones() as i32) + 21;
            obfuscated.push(((value % 0xff) as u8) ^ prev);
        }

        let marker = (48u8 + padding as u8) ^ obfuscated[0] ^ obfuscated[1];
        let mut blob = vec![marker];
        blob.extend_from_slice(&obfuscated);
        blob.extend(std::iter::repeat(0u8).take(padding));
        let spade = BASE64.encode(&blob);

        let key = decrypt_spade_a(&spade).expect("de-obfuscated key");
        assert_eq!(key, String::from_utf8_lossy(message).into_owned());
        // resolve_key must accept it as the raw hex key.
        let bytes = resolve_key(&spade).unwrap();
        assert_eq!(bytes.len(), 16);
    }

    #[test]
    fn file_name_sanitizes_like_the_js_port() {
        assert_eq!(
            create_file_name("A/B: C?", "", ".m4a"),
            "A_B_ C_ - unknown.m4a"
        );
        assert_eq!(
            create_file_name("", "Artist", ".flac"),
            "track - Artist.flac"
        );
    }
}
