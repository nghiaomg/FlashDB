//! Fetching a release file and proving it is the one that was published.

use crate::features::update::release::{Release, Version, client};
use ring::digest::{Context, SHA256};
use ring::signature::{ED25519, UnparsedPublicKey};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The public half of the release signing key, as hex. It is built into the
/// program, so the checksums are always checked against it; an empty key would
/// switch that signature check off.
const UPDATE_KEY: &str = include_str!("../../../packaging/update-key.pub");

/// The checksum each download was verified with, by path. The installer checks
/// the file against it again just before it runs.
static VERIFIED: Mutex<Vec<(PathBuf, Vec<u8>)>> = Mutex::new(Vec::new());

const SUMS: &str = "SHA256SUMS";
const SIGNATURE: &str = "SHA256SUMS.sig";
/// A release file holding its version and a newline. Its line among the signed
/// checksums is what ties the files to the version they are published as, so
/// that an old release cannot be put up again as a new one.
const VERSION: &str = "VERSION";
const LARGEST: u64 = 500 * 1024 * 1024;
const LARGEST_LIST: u64 = 64 * 1024;

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// The checksum that a `sha256sum` listing gives for `name`.
fn checksum_for(sums: &str, name: &str) -> Option<Vec<u8>> {
    sums.lines().find_map(|line| {
        let (checksum, file) = line.split_once(char::is_whitespace)?;
        // Binary mode puts a `*` before the name.
        (file.trim().trim_start_matches('*') == name)
            .then(|| from_hex(checksum))
            .flatten()
            .filter(|bytes| bytes.len() == 32)
    })
}

fn signed_by(key: &str, message: &[u8], signature: &[u8]) -> bool {
    from_hex(key).is_some_and(|key| {
        UnparsedPublicKey::new(&ED25519, key)
            .verify(message, signature)
            .is_ok()
    })
}

async fn small_file(release: &Release, name: &str) -> Result<Vec<u8>, String> {
    let asset = release
        .asset(name)
        .ok_or_else(|| format!("the release has no {name}"))?;
    if asset.size > LARGEST_LIST {
        return Err(format!("{name} is too large"));
    }
    let response = client()?
        .get(&asset.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| error.to_string())?;
    let body = response.bytes().await.map_err(|error| error.to_string())?;
    match body.len() as u64 > LARGEST_LIST {
        true => Err(format!("{name} is too large")),
        false => Ok(body.to_vec()),
    }
}

/// An empty directory only this user can open, so that nobody can swap the file
/// between the check and the installation.
fn fresh_directory(directory: &Path) -> Result<(), String> {
    if directory.exists() {
        std::fs::remove_dir_all(directory).map_err(|error| error.to_string())?;
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(directory).map_err(|error| error.to_string())
}

fn names_version(sums: &str, version: &Version) -> bool {
    let listed = ring::digest::digest(&SHA256, format!("{version}\n").as_bytes());
    checksum_for(sums, VERSION).is_some_and(|sum| sum == listed.as_ref())
}

/// Downloads the release file called `name` into `directory` and returns its
/// path once its checksum agrees and, when there is a key, the checksums are
/// signed and are those of this version.
/// `progress` is told the bytes received and the bytes expected.
pub async fn download(
    release: &Release,
    name: &str,
    directory: &Path,
    progress: impl FnMut(u64, u64) + Send,
) -> Result<PathBuf, String> {
    fetch(release, name, directory, UPDATE_KEY, progress).await
}

async fn fetch(
    release: &Release,
    name: &str,
    directory: &Path,
    key: &str,
    mut progress: impl FnMut(u64, u64) + Send,
) -> Result<PathBuf, String> {
    let asset = release
        .asset(name)
        .ok_or_else(|| format!("the release has no {name}"))?;
    if asset.size == 0 || asset.size > LARGEST {
        return Err(format!("{name} has an unexpected size"));
    }
    let sums = small_file(release, SUMS).await?;
    let listing = String::from_utf8_lossy(&sums);
    // An empty key must never turn the signature check off.
    if key.trim().is_empty() {
        return Err("this build has no update key, so updates cannot be checked".to_string());
    }
    let signature = small_file(release, SIGNATURE).await?;
    if !signed_by(key, &sums, &signature) {
        return Err("the release is not signed with the FlashDB key".to_string());
    }
    if !names_version(&listing, &release.version) {
        return Err(format!(
            "the signed files are not those of version {}",
            release.version
        ));
    }
    // A signed older release is still a valid signature: refuse it as an update.
    if release.version < crate::features::update::release::current() {
        return Err(format!(
            "release {} is older than the running version, so it is not installed",
            release.version
        ));
    }
    let expected =
        checksum_for(&listing, name).ok_or_else(|| format!("{SUMS} does not list {name}"))?;

    fresh_directory(directory)?;
    let path = directory.join(name);
    let mut file = std::fs::File::create(&path).map_err(|error| error.to_string())?;
    let mut response = client()?
        .get(&asset.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| error.to_string())?;
    let mut hash = Context::new(&SHA256);
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        received += chunk.len() as u64;
        if received > asset.size {
            return Err(format!("{name} is larger than published"));
        }
        hash.update(&chunk);
        file.write_all(&chunk).map_err(|error| error.to_string())?;
        progress(received, asset.size);
    }
    file.sync_all().map_err(|error| error.to_string())?;
    if hash.finish().as_ref() != expected.as_slice() {
        let _ = std::fs::remove_file(&path);
        return Err(format!("{name} does not match its checksum"));
    }
    remember(&path, &expected);
    Ok(path)
}

fn remember(path: &Path, digest: &[u8]) {
    let mut verified = VERIFIED.lock().unwrap_or_else(|error| error.into_inner());
    verified.retain(|(known, _)| known != path);
    verified.push((path.to_path_buf(), digest.to_vec()));
}

/// The SHA-256 of the file at `path`.
fn digest_of(path: &Path) -> Result<Vec<u8>, String> {
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut hash = Context::new(&SHA256);
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hash.finish().as_ref().to_vec())
}

/// The checksum `path` was verified with at download. A file this run never
/// verified is refused.
fn known_digest(path: &Path) -> Result<Vec<u8>, String> {
    VERIFIED
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .iter()
        .find(|(known, _)| known == path)
        .map(|(_, digest)| digest.clone())
        .ok_or_else(|| format!("{} was not downloaded and checked", path.display()))
}

/// Whether the file at `path` still holds what was verified when it was
/// downloaded. A file this run never verified is refused.
pub fn unchanged_since_download(path: &Path) -> Result<(), String> {
    let known = known_digest(path)?;
    match digest_of(path)? == known {
        true => Ok(()),
        false => Err(format!("{} changed after it was checked", path.display())),
    }
}

/// Copies the verified file at `path` to `copy` in one pass over a single open
/// handle: the bytes copied are the bytes hashed, so a file swapped after the
/// check cannot reach `copy`. Fails, leaving no copy, unless they hash to the
/// checksum verified at download.
pub fn verified_copy(path: &Path, copy: &Path) -> Result<(), String> {
    let known = known_digest(path)?;
    let mut source = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let _ = std::fs::remove_file(copy);
    let mut target = std::fs::File::create(copy).map_err(|error| error.to_string())?;
    let mut hash = Context::new(&SHA256);
    let mut buffer = vec![0u8; 64 * 1024];
    let copied = (|| -> Result<(), String> {
        loop {
            let read = source
                .read(&mut buffer)
                .map_err(|error| error.to_string())?;
            if read == 0 {
                break;
            }
            hash.update(&buffer[..read]);
            target
                .write_all(&buffer[..read])
                .map_err(|error| error.to_string())?;
        }
        target.sync_all().map_err(|error| error.to_string())?;
        match hash.finish().as_ref() == known.as_slice() {
            true => Ok(()),
            false => Err(format!("{} changed after it was checked", path.display())),
        }
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(copy);
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::update::release::Asset;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// A file that changes between its check and its run is refused, and one
    /// that was never checked is refused too.
    #[test]
    fn a_file_swapped_after_its_check_is_refused() {
        let directory =
            std::env::temp_dir().join(format!("flashdb-checked-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("FlashDB-setup.exe");
        std::fs::write(&path, b"release").unwrap();
        assert!(unchanged_since_download(&path).is_err(), "never checked");
        remember(&path, &digest_of(&path).unwrap());
        assert!(unchanged_since_download(&path).is_ok());
        std::fs::write(&path, b"swapped").unwrap();
        assert!(unchanged_since_download(&path).is_err());
        let copy = directory.join("FlashDB-setup.exe.install");
        assert!(verified_copy(&path, &copy).is_err(), "swapped file copied");
        assert!(!copy.exists());
        std::fs::write(&path, b"release").unwrap();
        remember(&path, &digest_of(&path).unwrap());
        verified_copy(&path, &copy).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"release");
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_checksum_is_found_by_the_whole_name() {
        let sum = "ab".repeat(32);
        let sums = format!("{sum}  app.exe.sig\n{sum} *app.exe\nzz  bad\n");
        assert_eq!(checksum_for(&sums, "app.exe"), Some(vec![0xab; 32]));
        assert_eq!(checksum_for(&sums, "app"), None);
        assert_eq!(checksum_for(&sums, "bad"), None);
    }

    #[test]
    fn only_the_right_key_signs() {
        let random = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&random).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let key = hex(pair.public_key().as_ref());
        let signature = pair.sign(b"sums");
        assert!(signed_by(&key, b"sums", signature.as_ref()));
        assert!(!signed_by(&key, b"other", signature.as_ref()));
        assert!(!signed_by(&"00".repeat(32), b"sums", signature.as_ref()));
        assert!(!signed_by("not hex", b"sums", signature.as_ref()));
    }

    /// A release whose files are served from this computer.
    async fn serve(files: Vec<(&'static str, Vec<u8>)>) -> Release {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let assets = files
            .iter()
            .map(|(name, body)| Asset {
                name: name.to_string(),
                url: format!("http://{address}/{name}"),
                size: body.len() as u64,
            })
            .collect();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 2048];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let asked = request.split_whitespace().nth(1).unwrap_or("/");
                let body = files
                    .iter()
                    .find(|(name, _)| asked.ends_with(&format!("/{name}")))
                    .map_or(&[][..], |(_, body)| body);
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(body).await;
            }
        });
        Release {
            version: Version(9, 0, 0),
            page: String::new(),
            assets,
        }
    }

    #[tokio::test]
    async fn a_download_is_kept_only_when_it_matches_what_was_published() {
        let program = b"the new program".to_vec();
        let sum = hex(ring::digest::digest(&SHA256, &program).as_ref());
        let version_line = |version: &str| {
            let listed = ring::digest::digest(&SHA256, format!("{version}\n").as_bytes());
            format!("{}  {VERSION}\n", hex(listed.as_ref()))
        };
        let sums = format!("{sum}  app\n{}", version_line("9.0.0")).into_bytes();
        let random = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&random).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let key = hex(pair.public_key().as_ref());
        let signature = pair.sign(&sums).as_ref().to_vec();
        let directory = std::env::temp_dir().join(format!("flashdb-get-{}", std::process::id()));

        let release = serve(vec![
            ("app", program.clone()),
            (SUMS, sums.clone()),
            (SIGNATURE, signature.clone()),
        ])
        .await;
        let mut seen = 0;
        let path = fetch(&release, "app", &directory, &key, |received, _| {
            seen = received
        })
        .await
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), program);
        assert_eq!(seen, program.len() as u64);

        // Signed by somebody else.
        let refused = fetch(&release, "app", &directory, &"11".repeat(32), |_, _| {}).await;
        assert!(refused.unwrap_err().contains("not signed"));

        // Another program under the same checksums.
        let release = serve(vec![
            ("app", b"something else!".to_vec()),
            (SUMS, sums.clone()),
            (SIGNATURE, signature.clone()),
        ])
        .await;
        let refused = fetch(&release, "app", &directory, &key, |_, _| {}).await;
        assert!(refused.unwrap_err().contains("checksum"));
        assert!(!directory.join("app").exists());

        // A build with no update key checks nothing, so it installs nothing.
        let refused = fetch(&release, "app", &directory, "", |_, _| {}).await;
        assert!(refused.unwrap_err().contains("no update key"));

        // A key is configured and the release carries no signature.
        let unsigned = serve(vec![("app", b"something else!".to_vec()), (SUMS, sums)]).await;
        let refused = fetch(&unsigned, "app", &directory, &key, |_, _| {}).await;
        assert!(refused.unwrap_err().contains(SIGNATURE));

        // Signed files of another version, or of none, published as this one.
        for listed in [version_line("0.1.8"), String::new()] {
            let sums = format!("{sum}  app\n{listed}").into_bytes();
            let signature = pair.sign(&sums).as_ref().to_vec();
            let release = serve(vec![
                ("app", program.clone()),
                (SUMS, sums),
                (SIGNATURE, signature),
            ])
            .await;
            let refused = fetch(&release, "app", &directory, &key, |_, _| {}).await;
            assert!(refused.unwrap_err().contains("version 9.0.0"), "{listed}");
        }
        let _ = std::fs::remove_dir_all(&directory);
    }
}
