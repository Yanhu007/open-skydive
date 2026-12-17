//! Local encrypted `SQLite` VFS task memory & paginated long-horizon history store
//! (`PRAGMA user_version = 4`).
//!
//! Provides:
//! - Optimistic-lock `state` table (`compare_and_swap_state`) and durable `pending` sync queue;
//! - AEAD `AES-256-GCM` encrypted VFS `files` table (`list` / `read` / `write` / `append` / `search` / `patch`)
//!   for task notes (`notes.md`, `task1/notes.md`) and cross-session memory (`memory.md`, `preferences.md`);
//! - Paginated `history_entries` and `<= 8 MiB` encrypted `history_blobs` with sequential
//!   `<= 64 KiB`-safe `DataChannel` chunking & reassembly (`memory.history.request` / `memory.attachment.request`).

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom as _, SystemRandom};
use rusqlite::{Connection, OptionalExtension as _, params};
use skydive_proto::{ClientEvent, MAX_MEMORY_ATTACHMENT_BYTES, MemoryHistoryEntry};
use thiserror::Error;

/// `SQLite` schema version (`PRAGMA user_version = 4`).
pub const MEMORY_VFS_SCHEMA_VERSION: i32 = 4;

/// Default raw byte chunk size (32 KiB raw -> ~43.7 KiB base64, safely under the 64 KiB JSON cap).
pub const DEFAULT_ATTACHMENT_CHUNK_BYTES: usize = 32 * 1024;

/// Errors returned by [`EncryptedMemoryVfs`].
#[derive(Debug, Error)]
pub enum MemoryVfsError {
    /// Underlying `SQLite` storage error.
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// AEAD encryption or authentication tag verification failure.
    #[error("encryption error: {0}")]
    Crypto(&'static str),
    /// Invalid or unsafe VFS path (for example path traversal `..` or empty path).
    #[error("invalid VFS path `{0}`")]
    InvalidPath(String),
    /// Optimistic concurrency revision conflict on `state` update.
    #[error("revision conflict: expected {expected}, actual {actual}")]
    RevisionConflict {
        /// Expected revision passed by caller.
        expected: u64,
        /// Current stored revision in `SQLite`.
        actual: u64,
    },
    /// Patch target substring was not found in the VFS file.
    #[error("patch target text not found in `{0}`")]
    PatchTargetMissing(String),
    /// Attachment exceeded `MAX_MEMORY_ATTACHMENT_BYTES` (8 MiB).
    #[error("attachment size {0} exceeds 8 MiB limit")]
    AttachmentTooLarge(usize),
    /// Requested attachment or file does not exist.
    #[error("not found: {0}")]
    NotFound(String),
    /// Chunk sequence was out of order, mismatched, or malformed.
    #[error("invalid chunk sequence: {0}")]
    InvalidChunk(String),
}

/// Single search match inside the encrypted VFS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfsSearchHit {
    /// Matching normalized VFS path (e.g., `task1/notes.md`).
    pub path: String,
    /// 1-based line number of the match.
    pub line_number: usize,
    /// Matching line content.
    pub line: String,
}

/// Pending outbound state mutation stored in the durable `pending` queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingMutation {
    /// Monotonic `SQLite` row sequence ID.
    pub seq: u64,
    /// Mutation kind tag.
    pub kind: String,
    /// Decrypted JSON or text payload.
    pub payload: String,
    /// Creation timestamp (Unix ms).
    pub created_at_ms: u64,
}

/// Paginated result returned by [`EncryptedMemoryVfs::fetch_history_page`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryPage {
    /// Entries returned on this page.
    pub entries: Vec<MemoryHistoryEntry>,
    /// Next exclusive cursor when additional rows exist.
    pub next_cursor: Option<u64>,
}

/// Encrypted local `SQLite` VFS + optimistic-lock state + paginated history store.
pub struct EncryptedMemoryVfs {
    conn: Mutex<Connection>,
    key: LessSafeKey,
    rng: SystemRandom,
}

impl std::fmt::Debug for EncryptedMemoryVfs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptedMemoryVfs")
            .field("schema_version", &MEMORY_VFS_SCHEMA_VERSION)
            .finish_non_exhaustive()
    }
}

impl EncryptedMemoryVfs {
    /// Opens (or creates) an encrypted `SQLite` VFS database at `path` using a 32-byte AES-256 key.
    pub fn open(path: &Path, key_bytes: &[u8; 32]) -> Result<Self, MemoryVfsError> {
        let conn = Connection::open(path)?;
        Self::from_connection(conn, key_bytes)
    }

    /// Creates an in-memory encrypted `SQLite` VFS database (ideal for tests and ephemeral sandboxes).
    pub fn open_in_memory(key_bytes: &[u8; 32]) -> Result<Self, MemoryVfsError> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn, key_bytes)
    }

    fn from_connection(conn: Connection, key_bytes: &[u8; 32]) -> Result<Self, MemoryVfsError> {
        let unbound =
            UnboundKey::new(&AES_256_GCM, key_bytes).map_err(|_| MemoryVfsError::Crypto("key"))?;
        let key = LessSafeKey::new(unbound);
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            CREATE TABLE IF NOT EXISTS state (
                key TEXT PRIMARY KEY,
                revision INTEGER NOT NULL,
                ciphertext BLOB NOT NULL,
                nonce BLOB NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS pending (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                ciphertext BLOB NOT NULL,
                nonce BLOB NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS files (
                path TEXT PRIMARY KEY,
                revision INTEGER NOT NULL,
                ciphertext BLOB NOT NULL,
                nonce BLOB NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS history_entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                step_index INTEGER NOT NULL,
                app_name TEXT NOT NULL,
                summary TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS history_blobs (
                attachment_id TEXT PRIMARY KEY,
                mime_type TEXT NOT NULL,
                byte_len INTEGER NOT NULL,
                ciphertext BLOB NOT NULL,
                nonce BLOB NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            PRAGMA user_version = 4;
            ",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
            key,
            rng: SystemRandom::new(),
        })
    }

    fn seal(
        &self,
        aad: &str,
        plaintext: &[u8],
    ) -> Result<(Vec<u8>, [u8; NONCE_LEN]), MemoryVfsError> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        self.rng
            .fill(&mut nonce_bytes)
            .map_err(|_| MemoryVfsError::Crypto("rng"))?;
        let nonce = Nonce::assume_unique_for_key(nonce_bytes);
        let mut in_out = plaintext.to_vec();
        self.key
            .seal_in_place_append_tag(nonce, Aad::from(aad.as_bytes()), &mut in_out)
            .map_err(|_| MemoryVfsError::Crypto("seal"))?;
        Ok((in_out, nonce_bytes))
    }

    fn open_sealed(
        &self,
        aad: &str,
        ciphertext: &[u8],
        nonce_bytes: &[u8],
    ) -> Result<Vec<u8>, MemoryVfsError> {
        let arr: [u8; NONCE_LEN] = nonce_bytes
            .try_into()
            .map_err(|_| MemoryVfsError::Crypto("nonce_len"))?;
        let nonce = Nonce::assume_unique_for_key(arr);
        let mut buf = ciphertext.to_vec();
        let plain = self
            .key
            .open_in_place(nonce, Aad::from(aad.as_bytes()), &mut buf)
            .map_err(|_| MemoryVfsError::Crypto("open"))?;
        Ok(plain.to_vec())
    }

    // ---- Optimistic-lock `state` & durable `pending` sync queue ----

    /// Reads a state key, returning `(revision, decrypted_value)` if present.
    pub fn get_state(&self, key: &str) -> Result<Option<(u64, String)>, MemoryVfsError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row: Option<(i64, Vec<u8>, Vec<u8>)> = conn
            .query_row(
                "SELECT revision, ciphertext, nonce FROM state WHERE key = ?1",
                params![key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((rev, ct, nonce)) = row else {
            return Ok(None);
        };
        let plain = self.open_sealed(&format!("state:{key}"), &ct, &nonce)?;
        let text = String::from_utf8(plain).map_err(|_| MemoryVfsError::Crypto("utf8"))?;
        Ok(Some((u64::try_from(rev).unwrap_or(0), text)))
    }

    /// Updates `key` only if the stored revision equals `expected_revision` (`0` for initial insert).
    pub fn compare_and_swap_state(
        &self,
        key: &str,
        expected_revision: u64,
        value: &str,
    ) -> Result<u64, MemoryVfsError> {
        let (ct, nonce) = self.seal(&format!("state:{key}"), value.as_bytes())?;
        let now = now_unix_ms_i64();
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current: Option<i64> = conn
            .query_row(
                "SELECT revision FROM state WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        let current_u64 = current.map_or(0, |r| u64::try_from(r).unwrap_or(0));
        if current_u64 != expected_revision {
            return Err(MemoryVfsError::RevisionConflict {
                expected: expected_revision,
                actual: current_u64,
            });
        }
        let next_rev = expected_revision + 1;
        let next_rev_i64 = i64::try_from(next_rev).unwrap_or(i64::MAX);
        if current.is_none() {
            conn.execute(
                "INSERT INTO state (key, revision, ciphertext, nonce, updated_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![key, next_rev_i64, ct, nonce.as_slice(), now],
            )?;
        } else {
            conn.execute(
                "UPDATE state SET revision = ?2, ciphertext = ?3, nonce = ?4, updated_at_ms = ?5 WHERE key = ?1",
                params![key, next_rev_i64, ct, nonce.as_slice(), now],
            )?;
        }
        Ok(next_rev)
    }

    /// Enqueues an encrypted pending mutation for disconnect-safe replay.
    pub fn enqueue_pending(&self, kind: &str, payload: &str) -> Result<u64, MemoryVfsError> {
        let (ct, nonce) = self.seal(&format!("pending:{kind}"), payload.as_bytes())?;
        let now = now_unix_ms_i64();
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.execute(
            "INSERT INTO pending (kind, ciphertext, nonce, created_at_ms) VALUES (?1, ?2, ?3, ?4)",
            params![kind, ct, nonce.as_slice(), now],
        )?;
        Ok(u64::try_from(conn.last_insert_rowid()).unwrap_or(0))
    }

    /// Peeks up to `limit` queued pending mutations in FIFO order.
    pub fn peek_pending(&self, limit: usize) -> Result<Vec<PendingMutation>, MemoryVfsError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stmt = conn.prepare(
            "SELECT seq, kind, ciphertext, nonce, created_at_ms FROM pending ORDER BY seq ASC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![i64::try_from(limit).unwrap_or(64)], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, kind, ct, nonce, created_at_ms) = row?;
            let plain = self.open_sealed(&format!("pending:{kind}"), &ct, &nonce)?;
            let payload = String::from_utf8(plain).map_err(|_| MemoryVfsError::Crypto("utf8"))?;
            out.push(PendingMutation {
                seq: u64::try_from(seq).unwrap_or(0),
                kind,
                payload,
                created_at_ms: u64::try_from(created_at_ms).unwrap_or(0),
            });
        }
        Ok(out)
    }

    /// Acknowledges and deletes all pending mutations with `seq <= up_to_seq`.
    pub fn ack_pending(&self, up_to_seq: u64) -> Result<usize, MemoryVfsError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let deleted = conn.execute(
            "DELETE FROM pending WHERE seq <= ?1",
            params![i64::try_from(up_to_seq).unwrap_or(i64::MAX)],
        )?;
        Ok(deleted)
    }

    // ---- Encrypted VFS (`list` / `read` / `write` / `append` / `search` / `patch`) ----

    /// Lists encrypted VFS paths matching `prefix` (empty prefix lists all paths).
    pub fn vfs_list(&self, prefix: &str) -> Result<Vec<String>, MemoryVfsError> {
        let clean = if prefix.trim().is_empty() {
            String::new()
        } else {
            normalize_vfs_path(prefix)?
        };
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stmt = conn.prepare("SELECT path FROM files ORDER BY path ASC")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let p = row?;
            if clean.is_empty() || p.starts_with(&clean) {
                out.push(p);
            }
        }
        Ok(out)
    }

    /// Reads and decrypts a VFS file (`notes.md`, `memory.md`, `preferences.md`, etc.).
    pub fn vfs_read(&self, path: &str) -> Result<Option<String>, MemoryVfsError> {
        let norm = normalize_vfs_path(path)?;
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row: Option<(Vec<u8>, Vec<u8>)> = conn
            .query_row(
                "SELECT ciphertext, nonce FROM files WHERE path = ?1",
                params![&norm],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((ct, nonce)) = row else {
            return Ok(None);
        };
        let plain = self.open_sealed(&format!("vfs:{norm}"), &ct, &nonce)?;
        let text = String::from_utf8(plain).map_err(|_| MemoryVfsError::Crypto("utf8"))?;
        Ok(Some(text))
    }

    /// Encrypts and writes `content` to `path`, returning the new file revision.
    pub fn vfs_write(&self, path: &str, content: &str) -> Result<u64, MemoryVfsError> {
        let norm = normalize_vfs_path(path)?;
        let (ct, nonce) = self.seal(&format!("vfs:{norm}"), content.as_bytes())?;
        let now = now_unix_ms_i64();
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let prev_rev: Option<i64> = conn
            .query_row(
                "SELECT revision FROM files WHERE path = ?1",
                params![&norm],
                |r| r.get(0),
            )
            .optional()?;
        let next_rev = prev_rev.map_or(1, |r| u64::try_from(r).unwrap_or(0) + 1);
        let next_rev_i64 = i64::try_from(next_rev).unwrap_or(i64::MAX);
        conn.execute(
            "INSERT INTO files (path, revision, ciphertext, nonce, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET
               revision = excluded.revision,
               ciphertext = excluded.ciphertext,
               nonce = excluded.nonce,
               updated_at_ms = excluded.updated_at_ms",
            params![&norm, next_rev_i64, ct, nonce.as_slice(), now],
        )?;
        Ok(next_rev)
    }

    /// Appends `text` to an existing (or new) encrypted VFS file.
    pub fn vfs_append(&self, path: &str, text: &str) -> Result<u64, MemoryVfsError> {
        let mut current = self.vfs_read(path)?.unwrap_or_default();
        current.push_str(text);
        self.vfs_write(path, &current)
    }

    /// Replaces the first occurrence of `old_str` with `new_str` inside an encrypted VFS file.
    pub fn vfs_patch(
        &self,
        path: &str,
        old_str: &str,
        new_str: &str,
    ) -> Result<u64, MemoryVfsError> {
        let norm = normalize_vfs_path(path)?;
        let current = self
            .vfs_read(&norm)?
            .ok_or_else(|| MemoryVfsError::NotFound(norm.clone()))?;
        if !current.contains(old_str) {
            return Err(MemoryVfsError::PatchTargetMissing(norm));
        }
        let updated = current.replacen(old_str, new_str, 1);
        self.vfs_write(&norm, &updated)
    }

    /// Performs case-insensitive substring search across all decrypted VFS files.
    pub fn vfs_search(&self, query: &str) -> Result<Vec<VfsSearchHit>, MemoryVfsError> {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let paths = self.vfs_list("")?;
        let mut hits = Vec::new();
        for p in paths {
            if let Some(content) = self.vfs_read(&p)? {
                for (idx, line) in content.lines().enumerate() {
                    if line.to_ascii_lowercase().contains(&needle) {
                        hits.push(VfsSearchHit {
                            path: p.clone(),
                            line_number: idx + 1,
                            line: line.to_owned(),
                        });
                    }
                }
            }
        }
        Ok(hits)
    }

    // ---- Paginated History & Chunked Attachment Blobs (`<= 8 MiB`) ----

    /// Appends one compact history entry for long-horizon task recall across `K=24` compactions.
    pub fn record_history(
        &self,
        session_id: &str,
        step_index: u32,
        app_name: &str,
        summary: &str,
    ) -> Result<u64, MemoryVfsError> {
        let now = now_unix_ms_i64();
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.execute(
            "INSERT INTO history_entries (session_id, step_index, app_name, summary, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![session_id, i64::from(step_index), app_name, summary, now],
        )?;
        Ok(u64::try_from(conn.last_insert_rowid()).unwrap_or(0))
    }

    /// Fetches up to `page_size` history entries with `id > cursor`.
    pub fn fetch_history_page(
        &self,
        cursor: u64,
        page_size: u16,
    ) -> Result<HistoryPage, MemoryVfsError> {
        let limit = usize::from(page_size.clamp(1, 200));
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut stmt = conn.prepare(
            "SELECT id, session_id, step_index, app_name, summary, created_at_ms
             FROM history_entries
             WHERE id > ?1
             ORDER BY id ASC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![
                i64::try_from(cursor).unwrap_or(i64::MAX),
                i64::try_from(limit + 1).unwrap_or(201)
            ],
            |r| {
                Ok(MemoryHistoryEntry {
                    id: u64::try_from(r.get::<_, i64>(0)?).unwrap_or(0),
                    session_id: r.get(1)?,
                    step_index: u32::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
                    app_name: r.get(3)?,
                    summary: r.get(4)?,
                    created_at_ms: u64::try_from(r.get::<_, i64>(5)?).unwrap_or(0),
                })
            },
        )?;
        let mut entries = Vec::with_capacity(limit + 1);
        for row in rows {
            entries.push(row?);
        }
        let has_more = entries.len() > limit;
        if has_more {
            entries.truncate(limit);
        }
        let next_cursor = if has_more {
            entries.last().map(|e| e.id)
        } else {
            None
        };
        Ok(HistoryPage {
            entries,
            next_cursor,
        })
    }

    /// Stores an encrypted attachment blob (`<= 8 MiB`, e.g., WebP keyframe or WAV audio clip).
    pub fn store_attachment(
        &self,
        attachment_id: &str,
        mime_type: &str,
        data: &[u8],
    ) -> Result<(), MemoryVfsError> {
        if data.len() > MAX_MEMORY_ATTACHMENT_BYTES {
            return Err(MemoryVfsError::AttachmentTooLarge(data.len()));
        }
        let (ct, nonce) = self.seal(&format!("blob:{attachment_id}"), data)?;
        let now = now_unix_ms_i64();
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        conn.execute(
            "INSERT INTO history_blobs (attachment_id, mime_type, byte_len, ciphertext, nonce, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(attachment_id) DO UPDATE SET
               mime_type = excluded.mime_type,
               byte_len = excluded.byte_len,
               ciphertext = excluded.ciphertext,
               nonce = excluded.nonce,
               created_at_ms = excluded.created_at_ms",
            params![
                attachment_id,
                mime_type,
                i64::try_from(data.len()).unwrap_or(i64::MAX),
                ct,
                nonce.as_slice(),
                now
            ],
        )?;
        Ok(())
    }

    /// Loads and decrypts an attachment blob, returning `(mime_type, raw_bytes)`.
    pub fn load_attachment(
        &self,
        attachment_id: &str,
    ) -> Result<(String, Vec<u8>), MemoryVfsError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row: Option<(String, Vec<u8>, Vec<u8>)> = conn
            .query_row(
                "SELECT mime_type, ciphertext, nonce FROM history_blobs WHERE attachment_id = ?1",
                params![attachment_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((mime, ct, nonce)) = row else {
            return Err(MemoryVfsError::NotFound(attachment_id.to_owned()));
        };
        let plain = self.open_sealed(&format!("blob:{attachment_id}"), &ct, &nonce)?;
        Ok((mime, plain))
    }

    /// Splits a stored attachment into sequential non-interleaved `ClientEvent::MemoryAttachmentChunk`
    /// events sized safely under the 64 KiB `DataChannel` JSON limit.
    pub fn build_attachment_chunks(
        &self,
        request_id: &str,
        attachment_id: &str,
        chunk_bytes: usize,
    ) -> Result<Vec<ClientEvent>, MemoryVfsError> {
        let (_, raw) = self.load_attachment(attachment_id)?;
        let step = chunk_bytes.clamp(1024, DEFAULT_ATTACHMENT_CHUNK_BYTES);
        let slices: Vec<&[u8]> = if raw.is_empty() {
            vec![&[]]
        } else {
            raw.chunks(step).collect()
        };
        let count = u16::try_from(slices.len())
            .map_err(|_| MemoryVfsError::AttachmentTooLarge(raw.len()))?;
        let mut out = Vec::with_capacity(slices.len());
        for (idx, slice) in slices.into_iter().enumerate() {
            out.push(ClientEvent::MemoryAttachmentChunk {
                request_id: request_id.to_owned(),
                attachment_id: attachment_id.to_owned(),
                index: u16::try_from(idx).unwrap_or(u16::MAX),
                count,
                data_base64: BASE64_STANDARD.encode(slice),
            });
        }
        Ok(out)
    }
}

/// Sequential non-interleaved reassembler for `ClientEvent::MemoryAttachmentChunk`.
#[derive(Debug, Default)]
pub struct AttachmentChunkAssembler {
    active_request: Option<String>,
    expected_index: u16,
    expected_count: u16,
    buf: Vec<u8>,
}

impl AttachmentChunkAssembler {
    /// Feeds the next sequential chunk; returns `Ok(Some(full_bytes))` once the final chunk arrives.
    pub fn push_chunk(
        &mut self,
        request_id: &str,
        index: u16,
        count: u16,
        data_base64: &str,
    ) -> Result<Option<Vec<u8>>, MemoryVfsError> {
        if count == 0 || index >= count {
            return Err(MemoryVfsError::InvalidChunk(format!(
                "invalid chunk index {index}/{count}"
            )));
        }
        if index == 0 {
            self.active_request = Some(request_id.to_owned());
            self.expected_index = 0;
            self.expected_count = count;
            self.buf.clear();
        } else if self.active_request.as_deref() != Some(request_id)
            || index != self.expected_index
            || count != self.expected_count
        {
            return Err(MemoryVfsError::InvalidChunk(format!(
                "out-of-order or interleaved chunk {index}/{count} for `{request_id}`"
            )));
        }
        let decoded = BASE64_STANDARD
            .decode(data_base64)
            .map_err(|_| MemoryVfsError::InvalidChunk("invalid base64 chunk".to_owned()))?;
        if self.buf.len() + decoded.len() > MAX_MEMORY_ATTACHMENT_BYTES {
            return Err(MemoryVfsError::AttachmentTooLarge(
                self.buf.len() + decoded.len(),
            ));
        }
        self.buf.extend_from_slice(&decoded);
        self.expected_index = index + 1;
        if self.expected_index == self.expected_count {
            self.active_request = None;
            return Ok(Some(std::mem::take(&mut self.buf)));
        }
        Ok(None)
    }
}

/// Normalizes and validates a relative VFS path (blocking traversal and absolute paths).
pub fn normalize_vfs_path(raw: &str) -> Result<String, MemoryVfsError> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.contains('\0')
        || trimmed
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(MemoryVfsError::InvalidPath(raw.to_owned()));
    }
    Ok(trimmed)
}

fn now_unix_ms_i64() -> i64 {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    i64::try_from(ms).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_vfs_supports_crud_patch_search_optimistic_lock_and_chunked_attachments() {
        let key = [0x42u8; 32];
        let vfs = EncryptedMemoryVfs::open_in_memory(&key).unwrap();

        // 1. Optimistic-lock state table + durable pending queue
        assert_eq!(vfs.get_state("task_state").unwrap(), None);
        let r1 = vfs
            .compare_and_swap_state("task_state", 0, "{\"step\":1}")
            .unwrap();
        assert_eq!(r1, 1);
        assert!(matches!(
            vfs.compare_and_swap_state("task_state", 0, "stale"),
            Err(MemoryVfsError::RevisionConflict {
                expected: 0,
                actual: 1
            })
        ));
        let r2 = vfs
            .compare_and_swap_state("task_state", 1, "{\"step\":2}")
            .unwrap();
        assert_eq!(r2, 2);
        assert_eq!(
            vfs.get_state("task_state").unwrap(),
            Some((2, "{\"step\":2}".to_owned()))
        );

        let seq1 = vfs.enqueue_pending("note_sync", "task1/notes.md").unwrap();
        let pending = vfs.peek_pending(10).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].seq, seq1);
        assert_eq!(vfs.ack_pending(seq1).unwrap(), 1);
        assert!(vfs.peek_pending(10).unwrap().is_empty());

        // 2. Encrypted VFS list/read/write/append/patch/search + path traversal rejection
        assert!(vfs.vfs_write("../escape.md", "bad").is_err());
        vfs.vfs_write("task1/notes.md", "Line A\nTarget: Q4 Revenue\n")
            .unwrap();
        vfs.vfs_append("task1/notes.md", "Status: pending\n")
            .unwrap();
        vfs.vfs_patch("task1/notes.md", "pending", "verified")
            .unwrap();
        vfs.vfs_write("preferences.md", "cursor_speed=balanced\n")
            .unwrap();

        assert_eq!(
            vfs.vfs_list("").unwrap(),
            vec!["preferences.md".to_owned(), "task1/notes.md".to_owned()]
        );
        let content = vfs.vfs_read("task1/notes.md").unwrap().unwrap();
        assert!(content.contains("Status: verified"));
        let hits = vfs.vfs_search("q4 revenue").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "task1/notes.md");

        // 3. Paginated history
        for step in 1..=5 {
            vfs.record_history("sess-1", step, "Excel", &format!("step {step} ok"))
                .unwrap();
        }
        let page1 = vfs.fetch_history_page(0, 2).unwrap();
        assert_eq!(page1.entries.len(), 2);
        let page2 = vfs
            .fetch_history_page(page1.next_cursor.unwrap(), 2)
            .unwrap();
        assert_eq!(page2.entries.len(), 2);
        let page3 = vfs
            .fetch_history_page(page2.next_cursor.unwrap(), 2)
            .unwrap();
        assert_eq!(page3.entries.len(), 1);
        assert!(page3.next_cursor.is_none());

        // 4. Encrypted attachment chunking & non-interleaved reassembly
        let blob: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
        vfs.store_attachment("att-1", "image/webp", &blob).unwrap();
        let chunks = vfs
            .build_attachment_chunks("req-1", "att-1", 32 * 1024)
            .unwrap();
        assert_eq!(chunks.len(), 3);

        let mut assembler = AttachmentChunkAssembler::default();
        let mut recovered = None;
        for ch in chunks {
            if let ClientEvent::MemoryAttachmentChunk {
                request_id,
                index,
                count,
                data_base64,
                ..
            } = ch
            {
                recovered = assembler
                    .push_chunk(&request_id, index, count, &data_base64)
                    .unwrap();
            }
        }
        assert_eq!(recovered.unwrap(), blob);
    }
}
