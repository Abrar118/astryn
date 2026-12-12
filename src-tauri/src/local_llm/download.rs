//! Downloads the on-device model files: resumable, checked against a pinned
//! SHA-256, and moved into place with an atomic rename only once the checksum
//! matches — so a partial or tampered file is never mistaken for the model.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone, Copy)]
pub struct FileSpec<'a> {
    pub name: &'a str,
    pub url: &'a str,
    /// Lowercase hex SHA-256 of the finished file.
    pub sha256: &'a str,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadError {
    /// Unreachable, cut off, or an unexpected HTTP status. A partial file is
    /// kept so the next attempt resumes.
    Network,
    /// The finished file didn't match its pinned hash; it was deleted.
    BadChecksum,
    Io,
    /// Stopped by the user; the partial file is kept.
    Canceled,
}

pub fn client() -> Result<reqwest::Client, DownloadError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        // A stalled connection fails (and can be resumed) instead of hanging.
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|_| DownloadError::Network)
}

fn part_path(dir: &Path, f: &FileSpec) -> PathBuf {
    dir.join(format!("{}.part", f.name))
}

/// A file is in place when it exists at its exact size (it only gets its final
/// name through the verified rename).
pub fn is_present(dir: &Path, f: &FileSpec) -> bool {
    std::fs::metadata(dir.join(f.name)).is_ok_and(|m| m.len() == f.size)
}

/// Bytes of the `.part` file already on disk (what a resume would skip).
pub fn partial_bytes(dir: &Path, f: &FileSpec) -> u64 {
    std::fs::metadata(part_path(dir, f)).map_or(0, |m| m.len())
}

fn sha256_hex(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Download every file in `files` into `dir`. `progress(done, total)` counts
/// bytes across all files. Files already in place are skipped.
pub async fn download_files(
    http: &reqwest::Client,
    dir: &Path,
    files: &[FileSpec<'_>],
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<(), DownloadError> {
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|_| DownloadError::Io)?;
    let total: u64 = files.iter().map(|f| f.size).sum();
    let mut finished = 0;
    for f in files {
        if !is_present(dir, f) {
            download_one(http, dir, f, cancel, |n| progress(finished + n, total)).await?;
        }
        finished += f.size;
        progress(finished, total);
    }
    Ok(())
}

async fn download_one(
    http: &reqwest::Client,
    dir: &Path,
    f: &FileSpec<'_>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<(), DownloadError> {
    let part = part_path(dir, f);
    let mut have = partial_bytes(dir, f);
    if have > f.size {
        let _ = tokio::fs::remove_file(&part).await;
        have = 0;
    }
    if have < f.size {
        let mut req = http.get(f.url).header("User-Agent", "astryn");
        if have > 0 {
            req = req.header("Range", format!("bytes={have}-"));
        }
        let mut resp = req.send().await.map_err(|_| DownloadError::Network)?;
        // Only a 206 that starts where we stopped is a resume; a plain 200 (the
        // server ignored the range) restarts the file from byte 0.
        let resumed = have > 0
            && resp.status().as_u16() == 206
            && resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with(&format!("bytes {have}-")));
        if !resumed && !resp.status().is_success() {
            // e.g. 416 for a stale part file: start clean next time.
            let _ = tokio::fs::remove_file(&part).await;
            return Err(DownloadError::Network);
        }
        let mut out = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(&part)
            .await
            .map_err(|_| DownloadError::Io)?;
        let mut written = if resumed { have } else { 0 };
        loop {
            if cancel.load(Ordering::SeqCst) {
                let _ = out.flush().await;
                return Err(DownloadError::Canceled);
            }
            let Some(chunk) = resp.chunk().await.map_err(|_| DownloadError::Network)? else {
                break;
            };
            out.write_all(&chunk).await.map_err(|_| DownloadError::Io)?;
            written += chunk.len() as u64;
            progress(written);
        }
        out.flush().await.map_err(|_| DownloadError::Io)?;
        if written != f.size {
            return Err(DownloadError::Network);
        }
    }

    // Verify off the async executor (a 1 GB read), then rename into place.
    let (p, want) = (part.clone(), f.sha256.to_string());
    let ok = tokio::task::spawn_blocking(move || sha256_hex(&p).map(|h| h == want))
        .await
        .map_err(|_| DownloadError::Io)?
        .map_err(|_| DownloadError::Io)?;
    if !ok {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(DownloadError::BadChecksum);
    }
    tokio::fs::rename(&part, dir.join(f.name))
        .await
        .map_err(|_| DownloadError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Serves `body` at any path over HTTP/1.1 on localhost; honours `Range: bytes=N-`
    /// unless `ignore_range`. Returns the base URL.
    async fn serve(body: Vec<u8>, ignore_range: bool) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                    let start = req
                        .split("range: bytes=")
                        .nth(1)
                        .and_then(|r| r.split('-').next())
                        .and_then(|n| n.trim().parse::<usize>().ok())
                        .filter(|_| !ignore_range);
                    let head = match start {
                        Some(s) => format!(
                            "HTTP/1.1 206 Partial Content\r\ncontent-range: bytes {s}-{}/{}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                            body.len() - 1,
                            body.len(),
                            body.len() - s
                        ),
                        None => format!(
                            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                            body.len()
                        ),
                    };
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&body[start.unwrap_or(0)..]).await;
                });
            }
        });
        format!("http://{addr}/model.bin")
    }

    fn hash(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn run(
        dir: &Path,
        url: &str,
        sha: &str,
        size: usize,
    ) -> impl std::future::Future<Output = Result<(), DownloadError>> {
        let (dir, url, sha) = (dir.to_path_buf(), url.to_string(), sha.to_string());
        async move {
            let spec = FileSpec {
                name: "model.bin",
                url: &url,
                sha256: &sha,
                size: size as u64,
            };
            download_files(
                &client().unwrap(),
                &dir,
                &[spec],
                &AtomicBool::new(false),
                |_, _| {},
            )
            .await
        }
    }

    #[tokio::test]
    async fn a_matching_download_is_renamed_into_place() {
        let body: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
        let url = serve(body.clone(), false).await;
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &url, &hash(&body), body.len())
            .await
            .unwrap();
        assert_eq!(std::fs::read(dir.path().join("model.bin")).unwrap(), body);
        assert!(!dir.path().join("model.bin.part").exists());
    }

    #[tokio::test]
    async fn a_wrong_hash_leaves_no_model_and_no_part_file() {
        let body = vec![7u8; 10_000];
        let url = serve(body.clone(), false).await;
        let dir = tempfile::tempdir().unwrap();
        let r = run(dir.path(), &url, &hash(b"something else"), body.len()).await;
        assert_eq!(r, Err(DownloadError::BadChecksum));
        assert!(!dir.path().join("model.bin").exists());
        assert!(!dir.path().join("model.bin.part").exists());
    }

    #[tokio::test]
    async fn a_partial_file_is_resumed_or_cleanly_restarted() {
        let body: Vec<u8> = (0..30_000u32).map(|i| (i % 199) as u8).collect();
        for ignore_range in [false, true] {
            let url = serve(body.clone(), ignore_range).await;
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("model.bin.part"), &body[..12_000]).unwrap();
            run(dir.path(), &url, &hash(&body), body.len())
                .await
                .unwrap();
            assert_eq!(
                std::fs::read(dir.path().join("model.bin")).unwrap(),
                body,
                "ignore_range={ignore_range}"
            );
        }
    }

    #[tokio::test]
    async fn cancel_keeps_the_part_file_and_never_creates_the_model() {
        let body = vec![1u8; 100_000];
        let url = serve(body.clone(), false).await;
        let dir = tempfile::tempdir().unwrap();
        let spec = FileSpec {
            name: "model.bin",
            url: &url,
            sha256: &hash(&body),
            size: body.len() as u64,
        };
        let r = download_files(
            &client().unwrap(),
            dir.path(),
            &[spec],
            &AtomicBool::new(true),
            |_, _| {},
        )
        .await;
        assert_eq!(r, Err(DownloadError::Canceled));
        assert!(!dir.path().join("model.bin").exists());
    }
}
