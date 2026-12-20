use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, SecondsFormat, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::db::{Database, DbResult, LoginRecord};

/// Cookie name holding the opaque device session token.
pub const SESSION_COOKIE_NAME: &str = "kiro-desk.sid";

/// How long a device stays logged in, slid forward on activity: 7 days.
pub const LOGIN_TTL_SECONDS: i64 = 60 * 60 * 24 * 7;

/// Minimum interval between `last_seen_at` writes (60 seconds).
pub const LAST_SEEN_WRITE_INTERVAL_MS: i64 = 60_000;

/// Public view of a logged-in device (never exposes the token hash).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: String,
    pub created_at: String,
    pub last_seen_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    pub current: bool,
}

/// Computes the lowercase hex SHA-256 digest of `text`, matching `server/src/util/hash.ts`.
pub fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    hex::encode(digest)
}

/// Compares secrets without leaking match length through timing by hashing both sides
/// with SHA-256 and comparing the fixed-size 32-byte digests in constant time.
pub fn secret_matches(supplied: Option<&str>, expected: &str) -> bool {
    let Some(supplied) = supplied else {
        return false;
    };
    let a = Sha256::digest(supplied.as_bytes());
    let b = Sha256::digest(expected.as_bytes());
    bool::from(a.as_slice().ct_eq(b.as_slice()))
}

/// Compares two hex-encoded hashes in constant time without leaking position.
pub fn hash_matches(a_hex: &str, b_hex: &str) -> bool {
    if a_hex.len() != b_hex.len() {
        return false;
    }
    let (Ok(a), Ok(b)) = (hex::decode(a_hex), hex::decode(b_hex)) else {
        return false;
    };
    bool::from(a.as_slice().ct_eq(b.as_slice()))
}

/// Generates a 32-byte random base64url session token (matching `randomBytes(32).toString('base64url')`).
pub fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Generates a 9-byte random base64url device id (matching `randomBytes(9).toString('base64url')`).
pub fn generate_login_id() -> String {
    let mut bytes = [0u8; 9];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Extracts a token from `Authorization: Bearer <token>` or a `?token=` query parameter.
pub fn extract_bearer_or_query_token(
    auth_header: Option<&str>,
    query_token: Option<&str>,
) -> Option<String> {
    if let Some(auth) = auth_header
        && let Some(rest) = auth.strip_prefix("Bearer ")
    {
        return Some(rest.trim().to_string());
    }
    if let Some(q) = query_token
        && !q.is_empty()
    {
        return Some(q.to_string());
    }
    None
}

/// Extracts the `kiro-desk.sid` value from an HTTP `Cookie` request header.
pub fn extract_session_cookie_from_header(cookie_header: Option<&str>) -> Option<String> {
    let header = cookie_header?;
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some((name, val)) = trimmed.split_once('=')
            && name.trim() == SESSION_COOKIE_NAME
        {
            let value = val.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn millis_to_iso(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_iso_millis(iso: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

/// High-level device session store backed by the `logins` table, matching
/// `server/src/session/logins.ts`.
pub struct LoginStore<'a> {
    db: &'a Database,
}

impl<'a> LoginStore<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    pub fn ttl_ms() -> i64 {
        LOGIN_TTL_SECONDS * 1000
    }

    /// Prunes expired logins as of now.
    pub fn prune_expired(&self) -> DbResult<usize> {
        self.prune_expired_at(Utc::now().timestamp_millis())
    }

    /// Prunes logins whose `last_seen_at` is older than `now_ms - ttl`.
    pub fn prune_expired_at(&self, now_ms: i64) -> DbResult<usize> {
        let cutoff = millis_to_iso(now_ms - Self::ttl_ms());
        self.db.prune_logins_before(&cutoff)
    }

    /// Creates a new device login and returns `(raw_token, record)`.
    /// Only the SHA-256 hash of `raw_token` is persisted in SQLite.
    pub fn create(&self, user_agent: Option<&str>) -> DbResult<(String, LoginRecord)> {
        self.create_at(user_agent, Utc::now().timestamp_millis())
    }

    pub fn create_at(
        &self,
        user_agent: Option<&str>,
        now_ms: i64,
    ) -> DbResult<(String, LoginRecord)> {
        let token = generate_session_token();
        let now_iso = millis_to_iso(now_ms);
        let record = LoginRecord {
            id: generate_login_id(),
            hash: sha256_hex(&token),
            created_at: now_iso.clone(),
            last_seen_at: now_iso,
            user_agent: user_agent.map(str::to_string),
        };
        self.db.insert_login(&record)?;
        Ok((token, record))
    }

    /// Verifies a raw session cookie token, sliding `last_seen_at` forward when older than
    /// 60 seconds and deleting the row if expired past 7 days.
    pub fn verify(&self, token: Option<&str>) -> DbResult<Option<LoginRecord>> {
        self.verify_at(token, Utc::now().timestamp_millis())
    }

    pub fn verify_at(&self, token: Option<&str>, now_ms: i64) -> DbResult<Option<LoginRecord>> {
        let Some(token) = token.filter(|t| !t.is_empty()) else {
            return Ok(None);
        };
        let hash = sha256_hex(token);
        let Some(mut record) = self.db.get_login_by_hash(&hash)? else {
            return Ok(None);
        };

        let last_seen_ms = parse_iso_millis(&record.last_seen_at).unwrap_or(0);
        if now_ms - last_seen_ms > Self::ttl_ms() {
            let _ = self.db.delete_login_by_id(&record.id)?;
            return Ok(None);
        }
        if now_ms - last_seen_ms >= LAST_SEEN_WRITE_INTERVAL_MS {
            record.last_seen_at = millis_to_iso(now_ms);
            self.db
                .update_login_last_seen(&record.id, &record.last_seen_at)?;
        }
        Ok(Some(record))
    }

    /// Lists all active devices (pruning expired ones first), marking the one owning `current_token`.
    pub fn list(&self, current_token: Option<&str>) -> DbResult<Vec<DeviceInfo>> {
        self.list_at(current_token, Utc::now().timestamp_millis())
    }

    pub fn list_at(&self, current_token: Option<&str>, now_ms: i64) -> DbResult<Vec<DeviceInfo>> {
        let _ = self.prune_expired_at(now_ms)?;
        let current_hash = current_token.filter(|t| !t.is_empty()).map(sha256_hex);
        let rows = self.db.list_logins()?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let current = current_hash
                    .as_deref()
                    .is_some_and(|ch| hash_matches(&r.hash, ch));
                DeviceInfo {
                    id: r.id,
                    created_at: r.created_at,
                    last_seen_at: r.last_seen_at,
                    user_agent: r.user_agent,
                    current,
                }
            })
            .collect())
    }

    pub fn revoke_token(&self, token: Option<&str>) -> DbResult<()> {
        if let Some(tok) = token.filter(|t| !t.is_empty()) {
            let _ = self.db.delete_login_by_hash(&sha256_hex(tok))?;
        }
        Ok(())
    }

    pub fn revoke_id(&self, id: &str) -> DbResult<bool> {
        self.db.delete_login_by_id(id)
    }

    pub fn revoke_all(&self) -> DbResult<()> {
        self.db.delete_all_logins()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_and_hash_matching_constant_time() {
        assert!(secret_matches(Some("my-secret-token"), "my-secret-token"));
        assert!(!secret_matches(Some("my-secret-toke"), "my-secret-token"));
        assert!(!secret_matches(Some("different-length"), "short"));
        assert!(!secret_matches(None, "my-secret-token"));
        assert!(secret_matches(Some(""), ""));

        let h1 = sha256_hex("abc");
        let h2 = sha256_hex("abc");
        let h3 = sha256_hex("abd");
        assert_eq!(h1.len(), 64);
        assert!(hash_matches(&h1, &h2));
        assert!(!hash_matches(&h1, &h3));
        assert!(!hash_matches(&h1, "short"));
        assert!(!hash_matches("zzzz", "zzzz"));
    }

    #[test]
    fn token_and_cookie_extraction() {
        assert_eq!(
            extract_bearer_or_query_token(Some("Bearer  tok123 "), Some("fallback")),
            Some("tok123".into())
        );
        assert_eq!(
            extract_bearer_or_query_token(Some("Basic abc"), Some("qtok")),
            Some("qtok".into())
        );
        assert_eq!(extract_bearer_or_query_token(None, Some("")), None);

        assert_eq!(
            extract_session_cookie_from_header(Some("a=1; kiro-desk.sid=sess_xyz; b=2")),
            Some("sess_xyz".into())
        );
        assert_eq!(
            extract_session_cookie_from_header(Some("kiro-desk.sid=; other=1")),
            None
        );
    }

    #[test]
    fn login_store_lifecycle_sliding_ttl_and_revocation() {
        let db = Database::open_in_memory().unwrap();
        let store = LoginStore::new(&db);

        let t0 = 1_700_000_000_000_i64;
        let (tok1, rec1) = store.create_at(Some("Safari/18"), t0).unwrap();
        let (tok2, rec2) = store.create_at(Some("Chrome/130"), t0 + 1000).unwrap();

        assert_ne!(tok1, tok2);
        assert_eq!(rec1.hash, sha256_hex(&tok1));
        assert_ne!(rec1.hash, tok1);

        // Within 60s -> verified without bumping last_seen_at
        let v1 = store.verify_at(Some(&tok1), t0 + 30_000).unwrap().unwrap();
        assert_eq!(v1.last_seen_at, rec1.last_seen_at);

        // Past 60s -> verified AND bumps last_seen_at
        let v2 = store.verify_at(Some(&tok1), t0 + 90_000).unwrap().unwrap();
        assert_ne!(v2.last_seen_at, rec1.last_seen_at);

        // Unknown token -> None
        assert!(
            store
                .verify_at(Some("invalid-token"), t0 + 90_000)
                .unwrap()
                .is_none()
        );

        // List devices marks only current token
        let devices = store.list_at(Some(&tok1), t0 + 90_000).unwrap();
        assert_eq!(devices.len(), 2);
        let d1 = devices.iter().find(|d| d.id == rec1.id).unwrap();
        let d2 = devices.iter().find(|d| d.id == rec2.id).unwrap();
        assert!(d1.current);
        assert!(!d2.current);

        // Expiry past 7 days deletes record and returns None
        let expired_time = t0 + 1000 + LoginStore::ttl_ms() + 1;
        assert!(
            store
                .verify_at(Some(&tok2), expired_time)
                .unwrap()
                .is_none()
        );

        // Revoke by id and revoke all
        assert!(store.revoke_id(&rec1.id).unwrap());
        assert!(!store.revoke_id(&rec1.id).unwrap());
        let (tok3, _) = store.create_at(None, t0).unwrap();
        store.revoke_token(Some(&tok3)).unwrap();
        assert!(store.verify_at(Some(&tok3), t0 + 10).unwrap().is_none());

        let _ = store.create_at(None, t0).unwrap();
        store.revoke_all().unwrap();
        assert!(store.list_at(None, t0 + 10).unwrap().is_empty());
    }
}
