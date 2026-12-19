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
    plugin::{Plugin, PluginContext, PluginMetadata},
};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use twilight_http::Client;

#[derive(Default)]
pub struct DiscordPlugin {
    task: Mutex<Option<(CancellationToken, JoinHandle<()>)>>,
}

impl Plugin for DiscordPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata::new("discord", "Discord Whitelist", env!("CARGO_PKG_VERSION"))
            .author("Infrarust")
            .description("Discord account linking and community whitelist")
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
            Ok(())
        })
    }
}

fn init_err(error: impl std::fmt::Display) -> PluginError {
    PluginError::InitFailed(error.to_string())
}
