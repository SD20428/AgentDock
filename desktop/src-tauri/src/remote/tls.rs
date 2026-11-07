//! TLS identity of the remote endpoint: a self-signed certificate created
//! once per data folder (`remote/cert.der`, `remote/key.der`, owner-only).
//! Phones pin its SHA-256 fingerprint, which they get from the pairing QR —
//! no public CA, no trust-on-first-use over the network.

use std::path::Path;
use std::sync::Arc;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};

pub struct Identity {
    pub cert: CertificateDer<'static>,
    pub key: Vec<u8>,
    /// SHA-256 of the certificate DER, lowercase hex.
    pub fingerprint: String,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn write_private(path: &Path, data: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| e.to_string())?;
        f.write_all(data).map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, data).map_err(|e| e.to_string())
    }
}

/// Load the identity, or create it on first use.
pub fn load_or_create(dir: &Path) -> Result<Identity, String> {
    let (cp, kp) = (dir.join("cert.der"), dir.join("key.der"));
    if let (Ok(c), Ok(k)) = (std::fs::read(&cp), std::fs::read(&kp)) {
        if !c.is_empty() && !k.is_empty() {
            return Ok(Identity {
                fingerprint: sha256_hex(&c),
                cert: CertificateDer::from(c),
                key: k,
            });
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("인증서 폴더를 만들 수 없습니다: {e}"))?;
    let ck = rcgen::generate_simple_self_signed(vec![
        "agentdock.local".to_string(),
        "localhost".to_string(),
    ])
    .map_err(|e| format!("인증서를 만들 수 없습니다: {e}"))?;
    let c = ck.cert.der().to_vec();
    let k = ck.signing_key.serialize_der();
    write_private(&kp, &k)?;
    write_private(&cp, &c)?;
    Ok(Identity {
        fingerprint: sha256_hex(&c),
        cert: CertificateDer::from(c),
        key: k,
    })
}

pub fn server_config(id: &Identity) -> Result<Arc<rustls::ServerConfig>, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(
            vec![id.cert.clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(id.key.clone())),
        )
        .map_err(|e| format!("TLS 설정 오류: {e}"))?;
    Ok(Arc::new(cfg))
}
