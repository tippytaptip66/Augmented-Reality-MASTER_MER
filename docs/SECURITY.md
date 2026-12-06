# Security Architecture & Threat Model (`SECURITY.md`)

## 1. Authentication & Session Controls
- **Password Hashing**: `argon2` (`Argon2id`, v0x13, memory-hard parameters: `m=19456 KiB, t=2, p=1` minimum OWASP baseline) with per-user CSPRNG 16-byte salt.
- **Access & Refresh Tokens**: Short-lived JWT access tokens (`15 min` default) + opaque 256-bit refresh tokens stored **only as SHA-256 hashes** in `sessions`. Refresh rotation invalidates the old token immediately; reuse of a previously rotated token revokes the entire `token_family_id` (mitigating token theft).
- **API Keys**: Prefixed (`ark_<8-char-prefix>_<32-byte-secret>`), stored exclusively as SHA-256 digests in `api_keys` with scoped permissions and expiration.
- **CSRF & CORS**: Cookie-authenticated mutating requests verify `X-CSRF-Token` using constant-time comparison; CORS enforces an explicit allow-list (`AR_CORS_ALLOWED_ORIGINS`) rather than wildcard `*` with credentials.

---

## 2. Untrusted Input, Upload & Archive Hardening
All uploaded files (images, videos, 3D meshes, SVGs, ZIP bundles, fonts) are treated as **hostile input**:
1. **Strict Size Caps**: 25 MB default for 3D models/images/SVGs; 250 MB default for videos; enforced on streaming body chunks before buffering in memory.
2. **Magic-Byte Signature Verification**: File headers validated (`glTF` magic `0x46546C67` for GLB, `PK\x03\x04` for ZIP/USDZ, PNG `\x89PNG`, JPEG `\xFF\xD8\xFF`, MP4 `ftyp`, STL binary/ASCII, PLY `ply\n`, SVG `<svg`/`<?xml`, TTF/OTF `0x00010000`/`OTTO`).
3. **Path Traversal & Zip-Slip Protection**: Every storage key and ZIP entry path is canonicalized and rejected if it contains `..`, absolute roots, null bytes, or drive prefixes.
4. **Archive Decompression Limits (ZIP-Bomb Defense)**: Bounded file count ($\le 128$ entries), bounded uncompressed size ($\le 128\text{ MB}$), and compression ratio cap ($\le 20:1$).
5. **SVG Sanitization**: `usvg` parses safe geometry paths only and strips `<script>`, event handlers, and external `<image href="http...">` SSRF references.
6. **Subprocess Sandboxing**: Optional external adapters (`ffmpeg`, `colmap`) execute via `std::process::Command` with direct argument arrays (never `sh -c` / `cmd /C`), sanitized environment, per-job temp directories, and strict wall-clock timeouts.
7. **Malware Scanner Hook**: Pluggable `MalwareScanner` trait supporting ClamAV `INSTREAM` daemon when configured.

---

## 3. Storage, Signed URLs & Privacy
- **Private-by-Default Assets**: `ar-database` enforces `owner_id` / organization membership checks on all reads/writes.
- **HMAC-SHA256 Signed URLs**: `/api/v1/assets/{id}/download?token=...&exp=...` validates constant-time HMAC signature and expiration timestamp before streaming; serves with `X-Content-Type-Options: nosniff`.
- **SQL Injection Prevention**: 100% parameterized SQLx queries; zero string-concatenated SQL.
- **Analytics Privacy**: Visitor IPs are transformed via keyed SHA-256 (`ip_hash`) in memory; raw IPs are never persisted.
- **Account Deletion**: `DELETE /api/v1/me` deletes owned assets from `ar-storage`, revokes sessions/API keys, records an audit event, and purges user PII.
- **AI Model Supply Chain**: `ar-inference` requires matching SHA-256 weight digests from `models/manifests/` and refuses pickle/executable model formats.
