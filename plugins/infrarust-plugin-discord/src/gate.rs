//! The Discord community gate, bound to the core `DiscordAuthorizer` slot.
//!
//! Decision order for a player the proxy has already verified with Mojang:
//! 1. no link: prepare a link code and request the Discord limbo stage.
//!    An existing live code is reused.
//! 2. linked: allow on the first confirmed membership in any listed guild.
//! 3. linked, and every guild answered NotMember: deny without a code, since
//!    a new code cannot fix a missing membership.
//! 4. any lookup failed without a confirmed member: `ServiceError::Unavailable`,
//!    which the core treats as a refusal. It is never an allow.

use std::collections::HashSet;
use std::sync::Arc;

use infrarust_api::error::ServiceError;
use infrarust_api::event::BoxFuture;
use infrarust_api::services::{
    AdmissionDecision, AdmissionGuard, AdmissionRequest, AdmissionRequirements,
};
use uuid::Uuid;

use crate::config::GateConfig;
use crate::membership::{Membership, MembershipChecker, parse_guild, parse_user};
use crate::store::{LinkBook, LinkError};

pub struct DiscordGate {
    links: Arc<LinkBook>,
    membership: Option<Arc<MembershipChecker>>,
    bypass_uuids: HashSet<Uuid>,
}

impl DiscordGate {
    pub fn new(
        links: Arc<LinkBook>,
        membership: Option<Arc<MembershipChecker>>,
        config: &GateConfig,
    ) -> Self {
        Self {
            links,
            membership,
            bypass_uuids: config.bypass_uuids.iter().copied().collect(),
        }
    }

    async fn decide(&self, request: AdmissionRequest) -> Result<AdmissionDecision, ServiceError> {
        if self.bypass_uuids.contains(&request.uuid) {
            return Ok(AdmissionDecision::Allow);
        }
        let guild_ids = request
            .policy
            .get("communities")
            .map(|value| {
                value.as_array().ok_or_else(|| {
                    ServiceError::OperationFailed(
                        "Discord admission policy `communities` must be an array".into(),
                    )
                })
            })
            .transpose()?
            .into_iter()
            .flatten()
            .map(|value| {
                value.as_str().ok_or_else(|| {
                    ServiceError::OperationFailed(
                        "Discord community IDs in admission policy must be strings".into(),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let guilds = guild_ids
            .iter()
            .map(|raw| {
                parse_guild(raw).ok_or_else(|| {
                    ServiceError::OperationFailed(format!("invalid Discord community ID `{raw}`"))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if guilds.is_empty() {
            return Ok(deny("This server has no Discord community configured."));
        }
        let Some(membership) = &self.membership else {
            return Err(ServiceError::Unavailable(
                "Discord bot is not configured".into(),
            ));
        };

        let Some(discord_id) = self.links.linked_discord(request.uuid).await else {
            return self.link_required(request.uuid).await;
        };
        let user = parse_user(&discord_id)
            .ok_or_else(|| ServiceError::OperationFailed("stored Discord ID is invalid".into()))?;

        let mut unavailable = false;
        for guild in guilds {
            match membership.check(user, guild).await {
                Ok(Membership::Member) => {
                    return Ok(AdmissionDecision::Allow);
                }
                Ok(Membership::NotMember) => {}
                Err(err) => {
                    tracing::warn!(
                        uuid = %request.uuid,
                        guild = %guild,
                        error = %err,
                        "Discord membership lookup failed"
                    );
                    unavailable = true;
                }
            }
        }

        if unavailable {
            return Err(ServiceError::Unavailable(
                "Discord membership could not be verified".into(),
            ));
        }
        Ok(deny("Join this server's Discord community to play here."))
    }

    async fn link_required(&self, uuid: Uuid) -> Result<AdmissionDecision, ServiceError> {
        match self.links.pending_code(uuid).await {
            Ok(_) => Ok(AdmissionDecision::Hold {
                handler: "discord-link".to_owned(),
            }),
            Err(LinkError::TooManyPending) => Ok(deny(
                "Too many players are linking right now. Try again in a few minutes.",
            )),
            Err(LinkError::MinecraftAlreadyLinked) => Err(ServiceError::Unavailable(
                "the account was linked concurrently; retry".into(),
            )),
            Err(err) => Err(ServiceError::OperationFailed(err.to_string())),
        }
    }
}

impl AdmissionGuard for DiscordGate {
    fn requirements(&self) -> AdmissionRequirements {
        AdmissionRequirements::new(true, true)
    }

    fn authorize(
        &self,
        request: AdmissionRequest,
    ) -> BoxFuture<'_, Result<AdmissionDecision, ServiceError>> {
        Box::pin(async move { self.decide(request).await })
    }
}

fn deny(reason: impl Into<String>) -> AdmissionDecision {
    AdmissionDecision::Deny {
        reason: Some(reason.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use infrarust_api::services::{AdmissionRequest, AdmissionStage};

    async fn gate() -> (tempfile::TempDir, DiscordGate) {
        let dir = tempfile::tempdir().unwrap();
        let links = Arc::new(
            LinkBook::open(dir.path(), std::time::Duration::from_secs(60), 5)
                .await
                .unwrap(),
        );
        (dir, DiscordGate::new(links, None, &GateConfig::default()))
    }
    fn request(policy: serde_json::Value) -> AdmissionRequest {
        AdmissionRequest::new(
            "Player",
            Uuid::new_v4(),
            true,
            "survival".into(),
            policy,
            AdmissionStage::InitialConnection,
        )
    }

    #[tokio::test]
    async fn empty_community_policy_denies() {
        let (_dir, gate) = gate().await;
        assert!(matches!(
            gate.decide(request(serde_json::json!({}))).await.unwrap(),
            AdmissionDecision::Deny { .. }
        ));
    }
    #[tokio::test]
    async fn malformed_community_policy_fails_closed() {
        let (_dir, gate) = gate().await;
        assert!(
            gate.decide(request(serde_json::json!({"communities":"bad"})))
                .await
                .is_err()
        );
        assert!(
            gate.decide(request(serde_json::json!({"communities":["bad-id"]})))
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn missing_bot_is_unavailable_for_configured_community() {
        let (_dir, gate) = gate().await;
        assert!(
            gate.decide(request(
                serde_json::json!({"communities":["599127180944998416"]})
            ))
            .await
            .is_err()
        );
    }
    #[tokio::test]
    async fn bypassed_uuid_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let links = Arc::new(
            LinkBook::open(dir.path(), std::time::Duration::from_secs(60), 5)
                .await
                .unwrap(),
        );
        let uuid = Uuid::new_v4();
        let cfg = GateConfig {
            bypass_uuids: vec![uuid],
        };
        let gate = DiscordGate::new(links, None, &cfg);
        assert_eq!(
            gate.decide(AdmissionRequest::new(
                "P",
                uuid,
                true,
                "s".into(),
                serde_json::json!({}),
                AdmissionStage::InitialConnection
            ))
            .await
            .unwrap(),
            AdmissionDecision::Allow
        );
    }

    #[tokio::test]
    async fn unlinked_player_is_held_for_linking() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let links = Arc::new(
            LinkBook::open(dir.path(), std::time::Duration::from_secs(60), 5)
                .await
                .unwrap(),
        );
        let http = Arc::new(twilight_http::Client::new("test-token".to_owned()));
        let membership = Arc::new(MembershipChecker::new(
            http,
            &crate::config::MembershipConfig::default(),
        ));
        let gate = DiscordGate::new(links, Some(membership), &GateConfig::default());
        let decision = gate
            .decide(request(serde_json::json!({
                "communities": ["599127180944998416"]
            })))
            .await
            .unwrap();
        assert_eq!(
            decision,
            AdmissionDecision::Hold {
                handler: "discord-link".into()
            }
        );
    }
}
