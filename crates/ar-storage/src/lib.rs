use ar_core::{ArError, ArResult, PlatformConfig, sha256_hex};
use async_trait::async_trait;
use bytes::Bytes;
use hmac::{Hmac, Mac};
use object_store::{ObjectStore, ObjectStoreExt, aws::AmazonS3Builder, path::Path as ObjPath};
use sha2::Sha256;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zip::ZipArchive;

type HmacSha256 = Hmac<Sha256>;

#[async_trait]
pub trait StorageBackend: Send + Sync {
    async fn put_bytes(&self, key: &str, data: Bytes) -> ArResult<()>;
    async fn get_bytes(&self, key: &str) -> ArResult<Bytes>;
    async fn delete(&self, key: &str) -> ArResult<()>;
    async fn exists(&self, key: &str) -> ArResult<bool>;
}

/// Content-addressed local filesystem storage with canonical path-traversal guards.
#[derive(Debug, Clone)]
pub struct LocalFsStorage {
    root: PathBuf,
}

impl LocalFsStorage {
    pub fn new(root: impl AsRef<Path>) -> ArResult<Self> {
        let root_path = root.as_ref().to_path_buf();
        std::fs::create_dir_all(&root_path)
            .map_err(|e| ArError::Storage(format!("create storage dir failed: {e}")))?;
        Ok(Self { root: root_path })
    }

    fn resolve_safe(&self, key: &str) -> ArResult<PathBuf> {
        sanitize_storage_key(key)?;
        let mut p = self.root.clone();
        for seg in key.split('/') {
            p.push(seg);
        }
        Ok(p)
    }
}

#[async_trait]
impl StorageBackend for LocalFsStorage {
    async fn put_bytes(&self, key: &str, data: Bytes) -> ArResult<()> {
        let path = self.resolve_safe(key)?;
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| ArError::Storage(e.to_string()))?;
        }
        let tmp = path.with_extension("tmp");
        tokio::fs::write(&tmp, &data)
            .await
            .map_err(|e| ArError::Storage(e.to_string()))?;
        tokio::fs::rename(&tmp, &path)
            .await
            .map_err(|e| ArError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn get_bytes(&self, key: &str) -> ArResult<Bytes> {
        let path = self.resolve_safe(key)?;
        let data = tokio::fs::read(&path).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ArError::NotFound(format!("storage object missing: {key}"))
            } else {
                ArError::Storage(e.to_string())
            }
        })?;
        Ok(Bytes::from(data))
    }

    async fn delete(&self, key: &str) -> ArResult<()> {
        let path = self.resolve_safe(key)?;
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(ArError::Storage(e.to_string())),
        }
    }

    async fn exists(&self, key: &str) -> ArResult<bool> {
        let path = self.resolve_safe(key)?;
        Ok(tokio::fs::try_exists(path).await.unwrap_or(false))
    }
}

/// S3 / MinIO compatible storage backend backed by `object_store`.
pub struct S3ObjectStorage {
    store: Arc<dyn ObjectStore>,
}

impl S3ObjectStorage {
    pub fn from_config(cfg: &PlatformConfig) -> ArResult<Self> {
        let store = AmazonS3Builder::new()
            .with_endpoint(&cfg.s3_endpoint)
            .with_bucket_name(&cfg.s3_bucket)
            .with_access_key_id(&cfg.s3_access_key)
            .with_secret_access_key(&cfg.s3_secret_key)
            .with_region(&cfg.s3_region)
            .with_allow_http(cfg.s3_endpoint.starts_with("http://"))
            .build()
            .map_err(|e| ArError::Storage(format!("S3/MinIO init failed: {e}")))?;
        Ok(Self {
            store: Arc::new(store),
        })
    }
}

#[async_trait]
impl StorageBackend for S3ObjectStorage {
    async fn put_bytes(&self, key: &str, data: Bytes) -> ArResult<()> {
        sanitize_storage_key(key)?;
        let path = ObjPath::from(key);
        self.store
            .put(&path, data.into())
            .await
            .map_err(|e| ArError::Storage(format!("S3 put failed: {e}")))?;
        Ok(())
    }

    async fn get_bytes(&self, key: &str) -> ArResult<Bytes> {
        sanitize_storage_key(key)?;
        let path = ObjPath::from(key);
        let res = self
            .store
            .get(&path)
            .await
            .map_err(|e| ArError::Storage(format!("S3 get failed: {e}")))?;
        res.bytes()
            .await
            .map_err(|e| ArError::Storage(format!("S3 read bytes failed: {e}")))
    }

    async fn delete(&self, key: &str) -> ArResult<()> {
        sanitize_storage_key(key)?;
        let path = ObjPath::from(key);
        self.store
            .delete(&path)
            .await
            .map_err(|e| ArError::Storage(format!("S3 delete failed: {e}")))?;
        Ok(())
    }

    async fn exists(&self, key: &str) -> ArResult<bool> {
        sanitize_storage_key(key)?;
        let path = ObjPath::from(key);
        Ok(self.store.head(&path).await.is_ok())
    }
}

#[async_trait]
pub trait MalwareScanner: Send + Sync {
    async fn scan_bytes(&self, filename: &str, data: &[u8]) -> ArResult<()>;
}

pub struct DefaultNoopScanner;

#[async_trait]
impl MalwareScanner for DefaultNoopScanner {
    async fn scan_bytes(&self, _filename: &str, _data: &[u8]) -> ArResult<()> {
        Ok(())
    }
}

/// Optional ClamAV clamd INSTREAM scanner integration.
pub struct ClamAvScanner {
    pub addr: String,
}

#[async_trait]
impl MalwareScanner for ClamAvScanner {
    async fn scan_bytes(&self, _filename: &str, data: &[u8]) -> ArResult<()> {
        let mut stream = tokio::net::TcpStream::connect(&self.addr)
            .await
            .map_err(|e| ArError::ExternalUnavailable(format!("clamav connect failed: {e}")))?;
        stream
            .write_all(b"zINSTREAM\0")
            .await
            .map_err(|e| ArError::Storage(e.to_string()))?;
        for chunk in data.chunks(32 * 1024) {
            let len = (chunk.len() as u32).to_be_bytes();
            stream
                .write_all(&len)
                .await
                .map_err(|e| ArError::Storage(e.to_string()))?;
            stream
                .write_all(chunk)
                .await
                .map_err(|e| ArError::Storage(e.to_string()))?;
        }
        stream
            .write_all(&0_u32.to_be_bytes())
            .await
            .map_err(|e| ArError::Storage(e.to_string()))?;
        let mut resp = Vec::new();
        stream
            .read_to_end(&mut resp)
            .await
            .map_err(|e| ArError::Storage(e.to_string()))?;
        let text = String::from_utf8_lossy(&resp);
        if text.contains("FOUND") {
            return Err(ArError::Validation(format!(
                "malware scanner rejected upload: {text}"
            )));
        }
        Ok(())
    }
}

pub fn build_storage(cfg: &PlatformConfig) -> ArResult<Arc<dyn StorageBackend>> {
    if cfg.storage_backend == "s3" || cfg.storage_backend == "minio" {
        Ok(Arc::new(S3ObjectStorage::from_config(cfg)?))
    } else {
        Ok(Arc::new(LocalFsStorage::new(&cfg.local_storage_dir)?))
    }
}

pub fn sanitize_storage_key(key: &str) -> ArResult<()> {
    if key.is_empty() || key.contains('\0') || key.starts_with('/') || key.contains('\\') {
        return Err(ArError::Validation("invalid storage key".to_string()));
    }
    for comp in Path::new(key).components() {
        match comp {
            Component::Normal(_) => {}
            _ => {
                return Err(ArError::Validation(
                    "path traversal forbidden in storage key".to_string(),
                ));
            }
        }
    }
    Ok(())
}

pub fn content_addressed_key(sha256: &str, ext: &str) -> String {
    let prefix = &sha256[..2.min(sha256.len())];
    let clean_ext = ext
        .trim_start_matches('.')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    if clean_ext.is_empty() {
        format!("objects/{prefix}/{sha256}")
    } else {
        format!("objects/{prefix}/{sha256}.{clean_ext}")
    }
}

/// Inspect file header magic bytes against declared filename extension.
pub fn validate_upload_signature(
    filename: &str,
    data: &[u8],
) -> ArResult<(&'static str, &'static str)> {
    if data.is_empty() {
        return Err(ArError::Validation("empty upload".to_string()));
    }
    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();

    match ext.as_str() {
        "glb" => {
            if data.len() < 12 || &data[0..4] != b"glTF" {
                return Err(ArError::UnsupportedMediaType(
                    "invalid GLB magic header".to_string(),
                ));
            }
            Ok(("model_3d", "model/gltf-binary"))
        }
        "gltf" => {
            let s = std::str::from_utf8(&data[..data.len().min(2048)])
                .map_err(|_| ArError::UnsupportedMediaType("invalid glTF UTF-8".to_string()))?;
            if !s.trim_start().starts_with('{') {
                return Err(ArError::UnsupportedMediaType(
                    "invalid glTF JSON".to_string(),
                ));
            }
            Ok(("model_3d", "model/gltf+json"))
        }
        "usdz" => {
            if data.len() < 4 || &data[0..4] != b"PK\x03\x04" {
                return Err(ArError::UnsupportedMediaType(
                    "USDZ must be a valid ZIP archive".to_string(),
                ));
            }
            inspect_zip_safe(data, 128, 128 * 1024 * 1024, 25)?;
            Ok(("model_3d", "model/vnd.usdz+zip"))
        }
        "zip" => {
            if data.len() < 4 || &data[0..4] != b"PK\x03\x04" {
                return Err(ArError::UnsupportedMediaType(
                    "invalid ZIP header".to_string(),
                ));
            }
            inspect_zip_safe(data, 128, 128 * 1024 * 1024, 25)?;
            Ok(("archive", "application/zip"))
        }
        "ply" => {
            if !data.starts_with(b"ply\n") && !data.starts_with(b"ply\r\n") {
                return Err(ArError::UnsupportedMediaType(
                    "invalid PLY header".to_string(),
                ));
            }
            Ok(("model_3d", "application/x-ply"))
        }
        "spz" => {
            // SPZ can be raw gzip-compressed (1f 8b) or unpacked SPZ magic 0x5053474e ("NGSP")
            let is_gz = data.len() >= 2 && data[0] == 0x1f && data[1] == 0x8b;
            let is_ngsp = data.len() >= 4 && &data[0..4] == b"NGSP";
            if !is_gz && !is_ngsp {
                return Err(ArError::UnsupportedMediaType(
                    "invalid SPZ header".to_string(),
                ));
            }
            Ok(("gaussian_splat", "application/x-spz"))
        }
        "stl" | "obj" | "x3d" | "fbx" => {
            let mime = match ext.as_str() {
                "stl" => "model/stl",
                "obj" => "model/obj",
                "x3d" => "model/x3d+xml",
                _ => "application/octet-stream",
            };
            if ext == "fbx" && !data.starts_with(b"Kaydara FBX Binary") {
                let head = std::str::from_utf8(&data[..data.len().min(256)]).unwrap_or("");
                if !head.contains("FBXHeaderExtension") {
                    return Err(ArError::UnsupportedMediaType(
                        "invalid FBX signature".to_string(),
                    ));
                }
            }
            Ok(("model_3d", mime))
        }
        "png" => {
            if data.len() < 8 || &data[0..8] != b"\x89PNG\r\n\x1a\n" {
                return Err(ArError::UnsupportedMediaType(
                    "invalid PNG signature".to_string(),
                ));
            }
            Ok(("image", "image/png"))
        }
        "jpg" | "jpeg" => {
            if data.len() < 3 || data[0..3] != [0xFF, 0xD8, 0xFF] {
                return Err(ArError::UnsupportedMediaType(
                    "invalid JPEG signature".to_string(),
                ));
            }
            Ok(("image", "image/jpeg"))
        }
        "webp" => {
            if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
                return Err(ArError::UnsupportedMediaType(
                    "invalid WebP signature".to_string(),
                ));
            }
            Ok(("image", "image/webp"))
        }
        "svg" => {
            let s = std::str::from_utf8(&data[..data.len().min(4096)])
                .map_err(|_| ArError::UnsupportedMediaType("SVG must be UTF-8".to_string()))?;
            let lower = s.to_lowercase();
            if !lower.contains("<svg") || lower.contains("<script") {
                return Err(ArError::UnsupportedMediaType(
                    "invalid or unsafe SVG content".to_string(),
                ));
            }
            Ok(("vector", "image/svg+xml"))
        }
        "ttf" | "otf" => {
            let valid = data.len() >= 4
                && (&data[0..4] == b"\x00\x01\x00\x00"
                    || &data[0..4] == b"OTTO"
                    || &data[0..4] == b"true");
            if !valid {
                return Err(ArError::UnsupportedMediaType(
                    "invalid font header".to_string(),
                ));
            }
            Ok(("font", "font/sfnt"))
        }
        "mp4" | "mov" => {
            if data.len() < 12 || &data[4..8] != b"ftyp" {
                return Err(ArError::UnsupportedMediaType(
                    "invalid MP4/MOV ftyp container".to_string(),
                ));
            }
            Ok((
                "video",
                if ext == "mov" {
                    "video/quicktime"
                } else {
                    "video/mp4"
                },
            ))
        }
        _ => Err(ArError::UnsupportedMediaType(format!(
            "unsupported file extension: .{ext}"
        ))),
    }
}

/// Validates ZIP entries against Zip-Slip path traversal and ZIP-bomb decompression ratios.
pub fn inspect_zip_safe(
    data: &[u8],
    max_entries: usize,
    max_total_uncompressed: u64,
    max_ratio: u64,
) -> ArResult<Vec<String>> {
    let mut archive = ZipArchive::new(Cursor::new(data))
        .map_err(|e| ArError::UnsupportedMediaType(format!("invalid zip archive: {e}")))?;
    if archive.len() > max_entries {
        return Err(ArError::PayloadTooLarge(format!(
            "archive exceeds maximum entry limit ({max_entries})"
        )));
    }
    let mut names = Vec::with_capacity(archive.len());
    let mut total_uncompressed = 0_u64;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| ArError::UnsupportedMediaType(e.to_string()))?;
        let name = entry
            .name()
            .map_err(|e| ArError::UnsupportedMediaType(format!("invalid zip entry name: {e}")))?
            .to_string();
        if name.contains("..")
            || name.starts_with('/')
            || name.starts_with('\\')
            || name.contains(':')
        {
            return Err(ArError::Validation(format!(
                "unsafe path in archive entry: {name}"
            )));
        }
        let declared_size = entry.size();
        total_uncompressed = total_uncompressed.saturating_add(declared_size);
        if total_uncompressed > max_total_uncompressed {
            return Err(ArError::PayloadTooLarge(
                "archive uncompressed size exceeds safety budget".to_string(),
            ));
        }
        let comp = entry.compressed_size().max(1);
        if declared_size / comp > max_ratio && declared_size > 1024 * 1024 {
            return Err(ArError::PayloadTooLarge(
                "archive compression ratio exceeds ZIP-bomb threshold".to_string(),
            ));
        }
        // Stream-count actual decompressed bytes up to declared budget + 1
        let mut buf = [0_u8; 8192];
        let mut read_sum = 0_u64;
        while let Ok(n) = entry.read(&mut buf) {
            if n == 0 {
                break;
            }
            read_sum += n as u64;
            if read_sum > max_total_uncompressed {
                return Err(ArError::PayloadTooLarge(
                    "actual decompressed archive bytes exceed limit".to_string(),
                ));
            }
        }
        names.push(name);
    }
    Ok(names)
}

pub fn sign_asset_download(secret: &str, asset_id: &str, exp_unix: i64) -> ArResult<String> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|e| ArError::Internal(e.to_string()))?;
    mac.update(format!("{asset_id}:{exp_unix}").as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

pub fn verify_asset_download(
    secret: &str,
    asset_id: &str,
    exp_unix: i64,
    token_hex: &str,
    now_unix: i64,
) -> ArResult<()> {
    if now_unix > exp_unix {
        return Err(ArError::Unauthorized("signed URL expired".to_string()));
    }
    let expected = sign_asset_download(secret, asset_id, exp_unix)?;
    let ok: bool = expected.as_bytes().ct_eq(token_hex.as_bytes()).into();
    if !ok {
        return Err(ArError::Unauthorized(
            "invalid signed download token".to_string(),
        ));
    }
    Ok(())
}

pub fn compute_upload_digest(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal_and_bad_magic() {
        assert!(sanitize_storage_key("../etc/passwd").is_err());
        assert!(sanitize_storage_key("objects/ab/cd.glb").is_ok());
        assert!(validate_upload_signature("model.glb", b"not-a-glb-file").is_err());
        assert!(
            validate_upload_signature("logo.svg", b"<svg><script>alert(1)</script></svg>").is_err()
        );
        assert!(
            validate_upload_signature("logo.svg", b"<svg viewBox=\"0 0 10 10\"></svg>").is_ok()
        );
    }

    #[test]
    fn signed_url_roundtrip_and_expiry() {
        let secret = "super-secret-signing-key";
        let sig = sign_asset_download(secret, "asset-1", 2000).unwrap();
        assert!(verify_asset_download(secret, "asset-1", 2000, &sig, 1500).is_ok());
        assert!(verify_asset_download(secret, "asset-1", 2000, &sig, 2500).is_err());
        assert!(verify_asset_download(secret, "asset-2", 2000, &sig, 1500).is_err());
    }
}
