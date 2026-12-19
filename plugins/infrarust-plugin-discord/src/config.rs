use std::{fmt, path::Path, time::Duration};

use serde::{Deserialize, Serialize};

pub const TOKEN_ENV: &str = "INFRARUST_BOT_TOKEN";
pub const TOKEN_FILE_ENV: &str = "INFRARUST_BOT_TOKEN_FILE";

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct DiscordConfig {
    pub bot: BotConfig,
    pub links: LinkConfig,
    pub gate: GateConfig,
    pub membership: MembershipConfig,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct BotConfig {
    pub token: String,
}
impl fmt::Debug for BotConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BotConfig")
            .field("token", &"[REDACTED]")
            .finish()
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct LinkConfig {
    pub code_ttl_seconds: u64,
    pub max_pending_codes: usize,
}
impl Default for LinkConfig {
    fn default() -> Self {
        Self {
            code_ttl_seconds: 600,
            max_pending_codes: 10_000,
        }
    }
}
impl LinkConfig {
    pub fn code_ttl(&self) -> Duration {
        Duration::from_secs(self.code_ttl_seconds.max(1))
    }
}
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct GateConfig {
    pub bypass_uuids: Vec<uuid::Uuid>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct MembershipConfig {
    pub positive_cache_seconds: u64,
    pub negative_cache_seconds: u64,
}
impl Default for MembershipConfig {
    fn default() -> Self {
        Self {
            positive_cache_seconds: 300,
            negative_cache_seconds: 60,
        }
    }
}
impl MembershipConfig {
    pub fn positive_ttl(&self) -> Duration {
        Duration::from_secs(self.positive_cache_seconds)
    }
    pub fn negative_ttl(&self) -> Duration {
        Duration::from_secs(self.negative_cache_seconds)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config file I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("config file is invalid: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("Discord bot token is missing")]
    MissingToken,
}

impl DiscordConfig {
    pub async fn load(path: &Path) -> Result<Self, ConfigError> {
        let mut cfg: Self = match tokio::fs::read_to_string(path).await {
            Ok(text) => toml::from_str(&text)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e.into()),
        };
        if let Some(value) = std::env::var_os(TOKEN_FILE_ENV) {
            cfg.bot.token = tokio::fs::read_to_string(value).await?.trim().to_owned();
        } else if let Ok(value) = std::env::var(TOKEN_ENV) {
            cfg.bot.token = value;
        }
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    #![allow(unsafe_code)]
    use super::*;
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    #[test]
    fn token_is_redacted() {
        assert!(
            !format!(
                "{:?}",
                BotConfig {
                    token: "secret".into()
                }
            )
            .contains("secret")
        );
    }
    #[tokio::test]
    async fn token_file_overrides_config() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("token");
        tokio::fs::write(&file, "file-token\n").await.unwrap();
        let previous_file = std::env::var_os(TOKEN_FILE_ENV);
        unsafe {
            std::env::set_var(TOKEN_FILE_ENV, &file);
        }
        let cfg = DiscordConfig::load(&dir.path().join("absent.toml"))
            .await
            .unwrap();
        unsafe {
            if let Some(value) = previous_file {
                std::env::set_var(TOKEN_FILE_ENV, value);
            } else {
                std::env::remove_var(TOKEN_FILE_ENV);
            }
        }
        assert_eq!(cfg.bot.token, "file-token");
    }
    #[tokio::test]
    async fn token_environment_overrides_config() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let previous_token = std::env::var_os(TOKEN_ENV);
        let previous_file = std::env::var_os(TOKEN_FILE_ENV);
        unsafe {
            std::env::remove_var(TOKEN_FILE_ENV);
            std::env::set_var(TOKEN_ENV, "env-token");
        }
        let cfg = DiscordConfig::load(&dir.path().join("absent.toml"))
            .await
            .unwrap();
        unsafe {
            if let Some(value) = previous_token {
                std::env::set_var(TOKEN_ENV, value);
            } else {
                std::env::remove_var(TOKEN_ENV);
            }
            if let Some(value) = previous_file {
                std::env::set_var(TOKEN_FILE_ENV, value);
            }
        }
        assert_eq!(cfg.bot.token, "env-token");
    }
}
