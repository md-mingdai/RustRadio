//! Qishui encrypted-audio decryptor smoke test.
//!
//! Two modes:
//!
//!   cargo run -p mr-providers --example qishui_decrypt_smoke
//!       Builds a synthetic AES-128-CTR encrypted M4A in memory and
//!       round-trips it through `qishui_audio::decrypt_track`.
//!
//!   cargo run -p mr-providers --example qishui_decrypt_smoke -- <file> <spade_a>
//!       Decrypts a real `#auth=`-captured Qishui file and writes
//!       `<file>.decrypted<.m4a|.flac>` next to it.

use mr_providers::qishui_audio;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 3 {
        decrypt_file(&args[1], &args[2]);
        return;
    }
    self_test();
}

fn decrypt_file(path: &str, spade_a: &str) {
    let input = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!("QISHUI_DECRYPT_ERROR 读取 {path} 失败：{err}");
            std::process::exit(2);
        }
    };
    match qishui_audio::decrypt_track(&input, spade_a) {
        Ok(audio) => {
            let output = format!("{path}.decrypted{}", audio.extension);
            if let Err(err) = std::fs::write(&output, &audio.buffer) {
                eprintln!("QISHUI_DECRYPT_ERROR 写入 {output} 失败：{err}");
                std::process::exit(3);
            }
            println!(
                "QISHUI_DECRYPT_OK bytes={} samples={} chunks={} flac={} content_type={} output={output}",
                audio.buffer.len(),
                audio.sample_count,
                audio.chunk_count,
                audio.is_flac,
                audio.content_type(),
            );
        }
        Err(err) => {
            eprintln!("QISHUI_DECRYPT_ERROR {err:#}");
            std::process::exit(4);
        }
    }
}

fn push_box(out: &mut Vec<u8>, name: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(payload);
}

/// Minimal `moov`/`mdat` pair with AES-128-CTR encrypted samples.
fn build_fixture(key: &[u8; 16], ivs: &[[u8; 16]], samples: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    push_box(&mut out, b"ftyp", b"M4A \x00\x00\x00\x00M4A mp42");

    let mut stsd_payload: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 1];
    push_box(&mut stsd_payload, b"enca", &[0u8; 28]);

    let mut stsz_payload: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 0];
    stsz_payload.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    for sample in samples {
        stsz_payload.extend_from_slice(&(sample.len() as u32).to_be_bytes());
    }

    let mut stco_payload: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 1];
    stco_payload.extend_from_slice(&0u32.to_be_bytes());

    let mut senc_payload: Vec<u8> = vec![0, 0, 0, 0];
    senc_payload.extend_from_slice(&(ivs.len() as u32).to_be_bytes());
    for iv in ivs {
        senc_payload.extend_from_slice(&iv[..8]);
    }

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

    let mut mdat_payload = Vec::new();
    for (index, sample) in samples.iter().enumerate() {
        let cipher = qishui_audio::aes_ctr_decrypt(key, &ivs[index], sample)
            .expect("fixture AES-CTR");
        mdat_payload.extend_from_slice(&cipher);
    }
    push_box(&mut out, b"mdat", &mdat_payload);
    out
}

fn self_test() {
    let key_hex = "00112233445566778899aabbccddeeff";
    let key: [u8; 16] = match hex::decode(key_hex)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
    {
        Some(key) => key,
        None => {
            eprintln!("QISHUI_DECRYPT_ERROR 内置密钥无效");
            std::process::exit(5);
        }
    };
    let iv1: [u8; 16] = [
        0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let iv2: [u8; 16] = [
        0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let samples: [&[u8]; 2] = [b"qishui decrypt smoke sample one", &[0x5au8; 41]];
    let fixture = build_fixture(&key, &[iv1, iv2], &samples);

    match qishui_audio::decrypt_track(&fixture, key_hex) {
        Ok(audio) => {
            let recovered_first = audio
                .buffer
                .windows(samples[0].len())
                .any(|window| window == samples[0]);
            let recovered_second = audio
                .buffer
                .windows(samples[1].len())
                .any(|window| window == samples[1]);
            let renamed = audio.buffer.windows(4).any(|window| window == b"mp4a")
                && !audio.buffer.windows(4).any(|window| window == b"enca");
            if !(recovered_first && recovered_second && renamed) {
                eprintln!(
                    "QISHUI_DECRYPT_SELFTEST_FAIL samples={recovered_first}/{recovered_second} renamed={renamed}"
                );
                std::process::exit(6);
            }
            println!(
                "QISHUI_DECRYPT_SELFTEST_OK bytes={} samples={} chunks={} extension={}",
                audio.buffer.len(),
                audio.sample_count,
                audio.chunk_count,
                audio.extension
            );
        }
        Err(err) => {
            eprintln!("QISHUI_DECRYPT_SELFTEST_FAIL {err:#}");
            std::process::exit(6);
        }
    }
}
