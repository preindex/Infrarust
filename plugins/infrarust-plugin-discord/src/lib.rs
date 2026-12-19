//! Optional Discord account linking and community admission guard.
mod bot;
pub mod config;
pub mod gate;
pub mod limbo;
pub mod limits;
pub mod membership;
pub mod store;

use crate::{
    config::DiscordConfig, gate::DiscordGate, limbo::DiscordLinkHandler,
    membership::MembershipChecker, store::LinkBook,
};
use infrarust_api::{
    error::PluginError,
    event::BoxFuture,
    plugin::{Plugin, PluginAdminPage, PluginContext, PluginMetadata},
    services::config_service::{ConfigService, ServerConfig},
};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use twilight_http::Client;

#[derive(Default)]
pub struct DiscordPlugin {
    task: Mutex<Option<(CancellationToken, JoinHandle<()>)>>,
    dashboard: Mutex<Option<DashboardState>>,
}

#[derive(Clone)]
struct DashboardState {
    links: Arc<LinkBook>,
    config: Arc<dyn ConfigService>,
    bot_configured: bool,
}

impl Plugin for DiscordPlugin {
    fn metadata(&self) -> PluginMetadata {
        let mut metadata =
            PluginMetadata::new("discord", "Discord Whitelist", env!("CARGO_PKG_VERSION"))
                .author("Infrarust")
                .description("Discord account linking and community whitelist");
        metadata.admin_page = Some(PluginAdminPage::new("dashboard", "Discord whitelist"));
        metadata
    }

    fn on_enable<'a>(
        &'a self,
        ctx: &'a dyn PluginContext,
    ) -> BoxFuture<'a, Result<(), PluginError>> {
        Box::pin(async move {
            let data = ctx.data_dir();
            let cfg_path = data.join("config.toml");
            let config = DiscordConfig::load(&cfg_path).await.map_err(init_err)?;
            let links = Arc::new(
                LinkBook::open(
                    &data,
                    config.links.code_ttl(),
                    config.links.max_pending_codes,
                )
                .await
                .map_err(init_err)?,
            );
            let (http, membership) = if config.bot.token.trim().is_empty() {
                (None, None)
            } else {
                let http = Arc::new(Client::new(config.bot.token.clone()));
                (
                    Some(http.clone()),
                    Some(Arc::new(MembershipChecker::new(http, &config.membership))),
                )
            };
            let gate = Arc::new(DiscordGate::new(links.clone(), membership, &config.gate));
            *self
                .dashboard
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(DashboardState {
                links: links.clone(),
                config: ctx.config_service(),
                bot_configured: http.is_some(),
            });
            ctx.register_limbo_handler(Box::new(DiscordLinkHandler::new(
                links.clone(),
                http.is_some(),
                &config.gate,
            )))?;
            ctx.register_admission_guard(gate)
                .map_err(|e| PluginError::InitFailed(e.to_string()))?;
            if let Some(http) = http {
                let token = config.bot.token.clone();
                let cancel = ctx.proxy_shutdown().child_token();
                let task_cancel = cancel.clone();
                let task = tokio::spawn(async move {
                    bot::run(token, http, links, task_cancel).await;
                });
                *self.task.lock().unwrap_or_else(PoisonError::into_inner) = Some((cancel, task));
            }
            Ok(())
        })
    }

    fn on_disable(&self) -> BoxFuture<'_, Result<(), PluginError>> {
        let task = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Box::pin(async move {
            if let Some((cancel, task)) = task {
                cancel.cancel();
                let _ = task.await;
            }
            *self
                .dashboard
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
            Ok(())
        })
    }

    fn admin_data<'a>(&'a self) -> BoxFuture<'a, Result<serde_json::Value, PluginError>> {
        let state = self
            .dashboard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Box::pin(async move {
            let state =
                state.ok_or_else(|| PluginError::from("Discord dashboard is unavailable"))?;
            let communities = discord_communities(&state.config.get_all_server_configs());
            Ok(dashboard_data(&state.links, state.bot_configured, communities).await)
        })
    }
}

fn discord_communities(servers: &[ServerConfig]) -> Vec<String> {
    let mut ids = std::collections::BTreeSet::new();
    for server in servers {
        if let Some(values) = server
            .admission_policies
            .get("discord")
            .and_then(|policy| policy.get("communities"))
            .and_then(serde_json::Value::as_array)
        {
            ids.extend(
                values
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned),
            );
        }
    }
    ids.into_iter().collect()
}

async fn dashboard_data(
    links: &LinkBook,
    bot_configured: bool,
    communities: Vec<String>,
) -> serde_json::Value {
    serde_json::json!({
        "status": if bot_configured { "token_configured" } else { "token_missing" },
        "link_count": links.link_count().await,
        "pending_count": links.pending_count().await,
        "community_config": {"guild_ids": communities, "count": communities.len()},
    })
}

fn init_err(error: impl std::fmt::Display) -> PluginError {
    PluginError::InitFailed(error.to_string())
}

#[cfg(test)]
mod dashboard_tests {
    use super::*;
    use infrarust_api::services::config_service::{ConfigWriteError, ServerSource};
    use infrarust_api::types::ServerId;

    struct TestConfig;
    impl infrarust_api::__sealed::Sealed for TestConfig {}
    impl ConfigService for TestConfig {
        fn get_server_config(&self, _: &ServerId) -> Option<ServerConfig> {
            None
        }
        fn get_server_config_by_domain(&self, _: &str) -> Option<ServerConfig> {
            None
        }
        fn get_all_server_configs(&self) -> Vec<ServerConfig> {
            vec![ServerConfig::new("survival".into()).admission_policy(
                "discord",
                serde_json::json!({"communities": ["599127180944998416"]}),
            )]
        }
        fn get_server_document(&self, _: &ServerId) -> Option<String> {
            None
        }
        fn list_server_sources(&self) -> Vec<ServerSource> {
            Vec::new()
        }
        fn get_proxy_config_document(&self) -> String {
            String::new()
        }
        fn get_effective_proxy_config_document(&self) -> String {
            String::new()
        }
        fn write_proxy_config_document(&self, _: &str) -> Result<(), ConfigWriteError> {
            Ok(())
        }
        fn get_value(&self, _: &str) -> Option<String> {
            None
        }
    }

    #[tokio::test]
    async fn admin_data_reports_status_counts_and_communities() {
        let dir = tempfile::tempdir().unwrap();
        let links = Arc::new(
            LinkBook::open(dir.path(), std::time::Duration::from_secs(60), 10)
                .await
                .unwrap(),
        );
        links.pending_code(uuid::Uuid::new_v4()).await.unwrap();
        let linked = uuid::Uuid::new_v4();
        let (code, _) = links.pending_code(linked).await.unwrap();
        links.redeem(&code, "100000000000000001").await.unwrap();
        let plugin = DiscordPlugin::default();
        *plugin.dashboard.lock().unwrap() = Some(DashboardState {
            links,
            config: Arc::new(TestConfig),
            bot_configured: true,
        });
        let data = plugin.admin_data().await.unwrap();
        assert_eq!(data["status"], "token_configured");
        assert_eq!(data["link_count"], 1);
        assert_eq!(data["pending_count"], 1);
        assert_eq!(data["community_config"]["count"], 1);
        assert_eq!(
            data["community_config"]["guild_ids"][0],
            "599127180944998416"
        );
    }
}
