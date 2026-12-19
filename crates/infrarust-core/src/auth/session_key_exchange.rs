//! Minecraft 26.4's X25519 session exchange and vanilla key schedule.

use data_encoding::BASE32HEX_NOPAD;
use ring::{
    agreement, hkdf, hmac,
    rand::{SecureRandom, SystemRandom},
};

use crate::error::CoreError;
use infrarust_protocol::packets::login::CEncryptionRequest;

const X509_PREFIX: &[u8] = &[
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x03, 0x21, 0x00,
];
const EXTRA_SALT: [i64; 3] = [
    3195254534265565831,
    8302438179253405948,
    6794457759077931664,
];

pub(crate) struct PendingExchange {
    private_key: agreement::EphemeralPrivateKey,
    public_key: Vec<u8>,
    salt: i64,
    protocol: i32,
    client_name: String,
}

pub(crate) struct SessionKeys {
    pub server_id: String,
    pub server_to_client_key: [u8; 16],
    pub server_to_client_iv: [u8; 16],
    pub client_to_server_key: [u8; 16],
    pub client_to_server_iv: [u8; 16],
}

impl PendingExchange {
    pub fn new(protocol: i32, client_name: &str) -> Result<(Self, CEncryptionRequest), CoreError> {
        let rng = SystemRandom::new();
        let private_key = agreement::EphemeralPrivateKey::generate(&agreement::X25519, &rng)
            .map_err(|_| CoreError::Auth("X25519 key generation failed".to_string()))?;
        let mut public_key = X509_PREFIX.to_vec();
        public_key.extend_from_slice(
            private_key
                .compute_public_key()
                .map_err(|_| CoreError::Auth("X25519 public key generation failed".to_string()))?
                .as_ref(),
        );
        let mut salt_bytes = [0; 8];
        rng.fill(&mut salt_bytes)
            .map_err(|_| CoreError::Auth("session salt generation failed".to_string()))?;
        let salt = i64::from_be_bytes(salt_bytes);
        let request = CEncryptionRequest {
            server_id: "server".to_string(),
            salt,
            public_key: public_key.clone(),
            verify_token: Vec::new(),
            should_authenticate: true,
        };
        Ok((
            Self {
                private_key,
                public_key,
                salt,
                protocol,
                client_name: client_name.to_string(),
            },
            request,
        ))
    }

    pub fn finish(
        self,
        client_public_key: &[u8],
        signature: &[u8],
    ) -> Result<SessionKeys, CoreError> {
        if client_public_key.len() != 44 || !client_public_key.starts_with(X509_PREFIX) {
            return Err(CoreError::Auth(
                "invalid X25519 SubjectPublicKeyInfo".to_string(),
            ));
        }
        if signature.len() != 32 {
            return Err(CoreError::Auth(
                "key exchange proof must be 32 bytes".to_string(),
            ));
        }
        let peer = agreement::UnparsedPublicKey::new(&agreement::X25519, &client_public_key[12..]);
        let shared = agreement::agree_ephemeral(self.private_key, &peer, |secret| secret.to_vec())
            .map_err(|_| CoreError::Auth("X25519 shared secret derivation failed".to_string()))?;
        derive_session_keys(
            &shared,
            self.salt,
            self.protocol,
            &self.public_key,
            client_public_key,
            &self.client_name,
            signature,
        )
    }
}

fn derive_session_keys(
    shared: &[u8],
    salt_value: i64,
    protocol: i32,
    server_public_key: &[u8],
    client_public_key: &[u8],
    client_name: &str,
    signature: &[u8],
) -> Result<SessionKeys, CoreError> {
    let mut salt = salt_value.to_be_bytes().to_vec();
    for value in EXTRA_SALT {
        salt.extend_from_slice(&value.to_be_bytes());
    }
    let connection = format!("a=server;b={client_name};protocol={protocol}");
    let auth = format!("a=server;b={client_name}");
    let derive = |label: &str, len: usize| -> Result<Vec<u8>, CoreError> {
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &salt).extract(shared);
        let info = [format!("{label};{connection}")];
        let info = if label == "authenticate" || label == "verify" {
            format!("{label};{auth}")
        } else {
            info[0].clone()
        };
        let out = HkdfLen(len);
        let mut bytes = vec![0; len];
        prk.expand(&[info.as_bytes()], out)
            .map_err(|_| CoreError::Auth("HKDF expansion failed".to_string()))?
            .fill(&mut bytes)
            .map_err(|_| CoreError::Auth("HKDF output failed".to_string()))?;
        Ok(bytes)
    };
    let server_key = derive("a_to_b", 16)?;
    let client_key = derive("b_to_a", 16)?;
    let auth_key = derive("authenticate", 32)?;
    let verify_key = derive("verify", 32)?;
    let server_name = "server";
    let mut transcript = Vec::new();
    transcript.extend_from_slice(&protocol.to_be_bytes());
    transcript.push(b'+');
    transcript.extend_from_slice(&salt_value.to_be_bytes());
    transcript.extend_from_slice(b"+\x01+");
    transcript.extend_from_slice(server_name.as_bytes());
    transcript.push(b'+');
    transcript.extend_from_slice(server_public_key);
    transcript.push(b'+');
    transcript.extend_from_slice(client_name.as_bytes());
    transcript.push(b'+');
    transcript.extend_from_slice(client_public_key);
    let verify_key = hmac::Key::new(hmac::HMAC_SHA256, &verify_key);
    hmac::verify(&verify_key, &transcript, signature)
        .map_err(|_| CoreError::Auth("invalid X25519 key exchange proof".to_string()))?;
    let auth_key = hmac::Key::new(hmac::HMAC_SHA256, &auth_key);
    let mut auth_transcript = server_public_key.to_vec();
    auth_transcript.push(b'+');
    auth_transcript.extend_from_slice(client_public_key);
    let auth_digest = hmac::sign(&auth_key, &auth_transcript);
    let server_id = BASE32HEX_NOPAD.encode(&auth_digest.as_ref()[..25]);
    let verify_digest = hmac::sign(&verify_key, &transcript);
    let seed = java_array_hash(verify_digest.as_ref());
    let mut random = JavaRandom::new(seed);
    let mut s2c_iv = [0; 16];
    random.next_bytes(&mut s2c_iv);
    let mut c2s_iv = [0; 16];
    random.next_bytes(&mut c2s_iv);
    Ok(SessionKeys {
        server_id,
        server_to_client_key: server_key
            .try_into()
            .map_err(|_| CoreError::Auth("invalid server key length".to_string()))?,
        server_to_client_iv: s2c_iv,
        client_to_server_key: client_key
            .try_into()
            .map_err(|_| CoreError::Auth("invalid client key length".to_string()))?,
        client_to_server_iv: c2s_iv,
    })
}

struct HkdfLen(usize);
impl hkdf::KeyType for HkdfLen {
    fn len(&self) -> usize {
        self.0
    }
}

fn java_array_hash(bytes: &[u8]) -> i32 {
    bytes.iter().fold(1i32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(i32::from(*byte as i8))
    })
}

struct JavaRandom(u64);
impl JavaRandom {
    fn new(seed: i32) -> Self {
        Self(((seed as i64 as u64) ^ 0x5DEECE66D) & ((1 << 48) - 1))
    }
    fn next(&mut self, bits: u32) -> u32 {
        self.0 = self.0.wrapping_mul(0x5DEECE66D).wrapping_add(0xB) & ((1 << 48) - 1);
        (self.0 >> (48 - bits)) as u32
    }
    fn next_bytes(&mut self, bytes: &mut [u8]) {
        for chunk in bytes.chunks_mut(4) {
            let mut value = self.next(32);
            for byte in chunk {
                *byte = value as u8;
                value >>= 8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::derive_session_keys;

    fn from_hex(value: &str) -> Vec<u8> {
        value
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                let pair = std::str::from_utf8(pair).expect("hex is ASCII");
                u8::from_str_radix(pair, 16).expect("hex pair")
            })
            .collect()
    }

    #[test]
    fn gate_authenticated_session_key_known_answer() {
        let shared = from_hex("47df5b1706819f04c9d5e4c321ca0c6bb3a417327f7065832594139f8740fd4d");
        let server_public = from_hex(
            "302a300506032b656e0321009ae55a19e16e7cca1090d28a0a0bfdf3f6520baa21396b47f6c5d674a5223700",
        );
        let client_public = from_hex(
            "302a300506032b656e0321000c3663bd4d628c6631ddced483ebb76e191ef4fde62c542d8b2c188f2879296b",
        );
        let signature =
            from_hex("3eefb2ea1d95bb3bd207aa58f9a88b945f48be3e53e495c48c8efac18d9d6360");
        let keys = derive_session_keys(
            &shared,
            81985529216486895,
            1073742174,
            &server_public,
            &client_public,
            "Notch",
            &signature,
        )
        .expect("Gate vector should verify");

        assert_eq!(keys.server_id, "0TE8IQADBPBPAVDLKLA1GAB3RV2I4SMO70PVR0KT");
        assert_eq!(
            keys.server_to_client_key.as_slice(),
            from_hex("3c66b44c0119a5559cc5b953c65f4a3e").as_slice()
        );
        assert_eq!(
            keys.client_to_server_key.as_slice(),
            from_hex("2c2b3e679fc77fe1b5a8e5d2664357be").as_slice()
        );
        assert_eq!(
            keys.server_to_client_iv.as_slice(),
            from_hex("5a1715088275f81730b426785b2fdfd3").as_slice()
        );
        assert_eq!(
            keys.client_to_server_iv.as_slice(),
            from_hex("ac4217eb7a356e779a4f3003b45f6c56").as_slice()
        );
        let mut encrypted = b"Velocity 26.4 known answer".to_vec();
        infrarust_protocol::crypto::EncryptCipher::with_iv(
            &keys.server_to_client_key,
            &keys.server_to_client_iv,
        )
        .encrypt(&mut encrypted);
        assert_eq!(
            encrypted,
            from_hex("81fb4e4676a3b50bfbb87fd71a057e43e332065b238d2b3db420")
        );
    }

    #[test]
    fn gate_session_key_known_answer_rejects_a_changed_proof() {
        let shared = from_hex("47df5b1706819f04c9d5e4c321ca0c6bb3a417327f7065832594139f8740fd4d");
        let server_public = from_hex(
            "302a300506032b656e0321009ae55a19e16e7cca1090d28a0a0bfdf3f6520baa21396b47f6c5d674a5223700",
        );
        let client_public = from_hex(
            "302a300506032b656e0321000c3663bd4d628c6631ddced483ebb76e191ef4fde62c542d8b2c188f2879296b",
        );
        let mut signature =
            from_hex("3eefb2ea1d95bb3bd207aa58f9a88b945f48be3e53e495c48c8efac18d9d6360");
        signature[0] ^= 1;
        assert!(
            derive_session_keys(
                &shared,
                81985529216486895,
                1073742174,
                &server_public,
                &client_public,
                "Notch",
                &signature,
            )
            .is_err()
        );
    }
}
