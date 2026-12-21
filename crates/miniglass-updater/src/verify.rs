use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

pub fn parse_sha256_sums(contents: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        if let (Some(hash), Some(file)) = (parts.next(), parts.next()) {
            let clean_file = file.trim_start_matches('*');
            map.insert(clean_file.to_string(), hash.to_ascii_lowercase());
        }
    }
    map
}

pub fn compute_file_sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

const MAX_ZIP_UNCOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;

pub fn verify_file_hash(path: &Path, expected_hex: &str) -> Result<bool> {
    let expected = expected_hex.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(false);
    }
    let actual = compute_file_sha256(path)?;
    Ok(actual.eq_ignore_ascii_case(expected))
}

/// Validates that every entry in a zip archive stays inside the extraction root
/// (preventing Zip Slip path traversal), avoids symlinks, and stays within an
/// uncompressed size cap.
pub fn validate_zip_archive_safe(zip_path: &Path) -> Result<()> {
    let file = File::open(zip_path).with_context(|| format!("open zip {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("parse zip {}", zip_path.display()))?;
    let mut total_uncompressed: u64 = 0;

    for i in 0..archive.len() {
        let entry = archive
            .by_index_raw(i)
            .with_context(|| format!("read zip entry #{i}"))?;
        if entry.enclosed_name().is_none() {
            anyhow::bail!("unsafe zip entry path rejected: {}", entry.name());
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| (mode & 0o170000) == 0o120000)
        {
            anyhow::bail!("zip symlink entry rejected: {}", entry.name());
        }
        total_uncompressed = total_uncompressed
            .checked_add(entry.size())
            .context("zip uncompressed size overflow")?;
        if total_uncompressed > MAX_ZIP_UNCOMPRESSED_BYTES {
            anyhow::bail!("zip archive uncompressed size exceeds safety limit");
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn parse_and_verify_sha256() {
        let sums = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  empty.bin\n\
                    b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9 *hello.txt\n";
        let map = parse_sha256_sums(sums);
        assert_eq!(
            map.get("empty.bin").map(String::as_str),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert_eq!(
            map.get("hello.txt").map(String::as_str),
            Some("b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9")
        );

        let dir = std::env::temp_dir().join("miniglass_sha_test");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("hello.txt");
        std::fs::write(&p, b"hello world").unwrap();
        assert!(verify_file_hash(&p, map.get("hello.txt").unwrap()).unwrap());
        assert!(!verify_file_hash(&p, "0000").unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn validate_zip_archive_rejects_zip_slip() {
        let dir = std::env::temp_dir().join(format!("miniglass_zip_slip_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let good_zip = dir.join("good.zip");
        {
            let file = File::create(&good_zip).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("miniglass.exe", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"ok").unwrap();
            writer.finish().unwrap();
        }
        assert!(validate_zip_archive_safe(&good_zip).is_ok());

        let evil_zip = dir.join("evil.zip");
        {
            let file = File::create(&evil_zip).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("../evil.exe", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"bad").unwrap();
            writer.finish().unwrap();
        }
        assert!(validate_zip_archive_safe(&evil_zip).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
