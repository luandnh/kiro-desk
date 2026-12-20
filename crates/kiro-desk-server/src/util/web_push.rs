//! Web Push VAPID key management, RFC 8291 (`aes128gcm`) payload encryption,
//! and HTTP delivery, matching `server/src/util/webPush.ts`.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use hkdf::Hkdf;
use p256::ecdh::EphemeralSecret;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::rand_core::OsRng;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use p256::{PublicKey, SecretKey};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use url::Url;

use kiro_desk_core::db::Database;

const VAPID_PUBLIC_KEY: &str = "vapid_public";
const VAPID_PRIVATE_KEY: &str = "vapid_private";
const RECORD_SIZE: u32 = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VapidKeys {
    pub public_key: String,
    pub private_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushNotificationPayload {
    pub title: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushSendResult {
    pub sent: usize,
    pub failed: usize,
    pub pruned: usize,
}

/// Reads or lazily generates and persists P-256 VAPID keys in `app_kv`.
pub fn get_vapid_keys(db: &Database) -> Result<VapidKeys, String> {
    let existing_pub = db.get_kv(VAPID_PUBLIC_KEY).map_err(|e| e.to_string())?;
    let existing_priv = db.get_kv(VAPID_PRIVATE_KEY).map_err(|e| e.to_string())?;
    if let (Some(public_key), Some(private_key)) = (existing_pub, existing_priv)
        && !public_key.is_empty()
        && !private_key.is_empty()
    {
        return Ok(VapidKeys {
            public_key,
            private_key,
        });
    }

    let secret = SecretKey::random(&mut OsRng);
    let raw_pub = secret.public_key().to_encoded_point(false);
    let pub_b64 = URL_SAFE_NO_PAD.encode(raw_pub.as_bytes());
    let priv_pem = secret
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|e| e.to_string())?
        .to_string();

    db.set_kv(VAPID_PUBLIC_KEY, &pub_b64)
        .map_err(|e| e.to_string())?;
    db.set_kv(VAPID_PRIVATE_KEY, &priv_pem)
        .map_err(|e| e.to_string())?;

    Ok(VapidKeys {
        public_key: pub_b64,
        private_key: priv_pem,
    })
}

fn base64url_json(val: &serde_json::Value) -> String {
    URL_SAFE_NO_PAD.encode(val.to_string().as_bytes())
}

/// Builds a VAPID `Authorization` header (`vapid t=<jwt>, k=<publicKey>`) using ES256.
pub fn build_vapid_auth_header(
    db: &Database,
    endpoint: &str,
    subject: &str,
) -> Result<String, String> {
    let keys = get_vapid_keys(db)?;
    let parsed = Url::parse(endpoint).map_err(|e| e.to_string())?;
    let origin = parsed.origin().ascii_serialization();
    let exp = Utc::now().timestamp() + 12 * 3600;

    let header = base64url_json(&serde_json::json!({ "typ": "JWT", "alg": "ES256" }));
    let claims = base64url_json(&serde_json::json!({
        "aud": origin,
        "exp": exp,
        "sub": subject,
    }));
    let signing_input = format!("{header}.{claims}");

    let secret = SecretKey::from_pkcs8_pem(&keys.private_key).map_err(|e| e.to_string())?;
    let signing_key = SigningKey::from(secret);
    let sig: Signature = signing_key.sign(signing_input.as_bytes());
    let sig_b64 = URL_SAFE_NO_PAD.encode(sig.to_bytes());
    Ok(format!(
        "vapid t={signing_input}.{sig_b64}, k={}",
        keys.public_key
    ))
}

/// Encrypts a Web Push payload using RFC 8291 (`aes128gcm` content encoding).
pub fn encrypt_web_push_payload(
    plaintext: &str,
    p256dh_b64url: &str,
    auth_b64url: &str,
) -> Result<Vec<u8>, String> {
    let ua_public_bytes = URL_SAFE_NO_PAD
        .decode(p256dh_b64url)
        .map_err(|_| "Invalid p256dh public key".to_string())?;
    let auth_secret = URL_SAFE_NO_PAD
        .decode(auth_b64url)
        .map_err(|_| "Invalid auth secret".to_string())?;

    if ua_public_bytes.len() != 65 || ua_public_bytes[0] != 0x04 {
        return Err("Invalid p256dh public key".to_string());
    }
    if auth_secret.len() < 16 {
        return Err("Invalid auth secret".to_string());
    }

    let ua_public = PublicKey::from_sec1_bytes(&ua_public_bytes)
        .map_err(|_| "Invalid p256dh public key".to_string())?;
    let as_secret = EphemeralSecret::random(&mut OsRng);
    let as_public_point = as_secret.public_key().to_encoded_point(false);
    let as_public_bytes = as_public_point.as_bytes();
    let shared = as_secret.diffie_hellman(&ua_public);

    let mut salt = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);

    // RFC 8291 Section 3.3: IKM
    let mut key_info = Vec::with_capacity(14 + ua_public_bytes.len() + as_public_bytes.len());
    key_info.extend_from_slice(b"WebPush: info\0");
    key_info.extend_from_slice(&ua_public_bytes);
    key_info.extend_from_slice(as_public_bytes);

    let hk_ikm = Hkdf::<Sha256>::new(Some(&auth_secret), shared.raw_secret_bytes().as_slice());
    let mut ikm = [0u8; 32];
    hk_ikm
        .expand(&key_info, &mut ikm)
        .map_err(|_| "HKDF IKM expand failed".to_string())?;

    // RFC 8291 Section 3.4: CEK (16 bytes) & NONCE (12 bytes)
    let hk_prk = Hkdf::<Sha256>::new(Some(&salt), &ikm);
    let mut cek = [0u8; 16];
    hk_prk
        .expand(b"Content-Encoding: aes128gcm\0", &mut cek)
        .map_err(|_| "HKDF CEK expand failed".to_string())?;
    let mut nonce_bytes = [0u8; 12];
    hk_prk
        .expand(b"Content-Encoding: nonce\0", &mut nonce_bytes)
        .map_err(|_| "HKDF nonce expand failed".to_string())?;

    // RFC 8188 Section 2: plaintext || 0x02
    let mut padded = Vec::with_capacity(plaintext.len() + 1);
    padded.extend_from_slice(plaintext.as_bytes());
    padded.push(0x02);

    let cipher = Aes128Gcm::new_from_slice(&cek).map_err(|e| e.to_string())?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), padded.as_slice())
        .map_err(|e| e.to_string())?;

    // RFC 8188 Section 2.1 header: salt(16) || rs(4) || idlen(1) || keyid(65)
    let mut out = Vec::with_capacity(16 + 4 + 1 + as_public_bytes.len() + ciphertext.len());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    out.push(as_public_bytes.len() as u8);
    out.extend_from_slice(as_public_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Sends an encrypted push notification to all registered subscriptions. Never panics.
pub async fn send_push_notification(
    db: &Database,
    payload: &PushNotificationPayload,
) -> PushSendResult {
    let mut result = PushSendResult::default();
    let Ok(subs) = db.list_push_subscriptions() else {
        return result;
    };
    if subs.is_empty() {
        return result;
    }
    let Ok(json) = serde_json::to_string(payload) else {
        return result;
    };
    let client = reqwest::Client::new();

    for sub in subs {
        let encrypted = match encrypt_web_push_payload(&json, &sub.p256dh, &sub.auth) {
            Ok(b) => b,
            Err(_) => {
                result.failed += 1;
                continue;
            }
        };
        let auth_header =
            match build_vapid_auth_header(db, &sub.endpoint, "mailto:kiro-desk@localhost") {
                Ok(h) => h,
                Err(_) => {
                    result.failed += 1;
                    continue;
                }
            };

        let resp = client
            .post(&sub.endpoint)
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .header("TTL", "60")
            .header("Authorization", auth_header)
            .body(encrypted)
            .send()
            .await;

        match resp {
            Ok(r) if r.status().as_u16() == 404 || r.status().as_u16() == 410 => {
                let _ = db.delete_push_subscription(&sub.endpoint);
                result.pruned += 1;
            }
            Ok(r) if r.status().is_success() => {
                result.sent += 1;
            }
            _ => {
                result.failed += 1;
            }
        }
    }
    result
}
