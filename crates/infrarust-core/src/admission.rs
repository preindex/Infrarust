//! Generic admission checks for plugin-owned policies.
#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use infrarust_api::limbo::context::LimboEntryContext;
use infrarust_api::player::Player;
use infrarust_api::services::{
    AdmissionDecision, AdmissionGuard, AdmissionRequest, AdmissionStage, ProviderKind,
    ProviderRejected,
};
use infrarust_api::types::{Component, ServerId};
use infrarust_config::ServerConfig;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::player::PlayerSession;
use crate::routing::DomainRouter;
use crate::util::sync::{read, write};

const TIMEOUT: Duration = Duration::from_secs(5);
const UNAVAILABLE: &str = "Admission verification is unavailable right now.";
const UNVERIFIED: &str = "This server requires a verified Minecraft account.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmissionRegistration(u64);

struct GuardSlot {
    generation: AdmissionRegistration,
    guard: Arc<dyn AdmissionGuard>,
}

#[must_use]
pub struct Admission {
    server: ServerId,
    config: Arc<ServerConfig>,
    guards: Vec<(String, AdmissionRegistration)>,
}

pub enum Authorization {
    Admitted(Admission),
    Hold {
        namespace: String,
        handler: String,
        authenticated_uuid: Uuid,
    },
}

#[derive(Default)]
pub struct AdmissionService {
    guards: RwLock<HashMap<String, GuardSlot>>,
    generation: AtomicU64,
}

impl AdmissionService {
    pub fn register(
        &self,
        owner: &str,
        guard: Arc<dyn AdmissionGuard>,
    ) -> Result<AdmissionRegistration, ProviderRejected> {
        let mut guards = write(&self.guards);
        if guards.contains_key(owner) {
            return Err(ProviderRejected::AlreadyRegistered {
                kind: ProviderKind::AdmissionGuard,
            });
        }
        let registration =
            AdmissionRegistration(self.generation.fetch_add(1, Ordering::Relaxed) + 1);
        guards.insert(
            owner.to_owned(),
            GuardSlot {
                generation: registration,
                guard,
            },
        );
        tracing::info!(plugin = %owner, "admission guard registered");
        Ok(registration)
    }

    pub fn unregister(&self, owner: &str, registration: AdmissionRegistration) -> bool {
        let mut guards = write(&self.guards);
        if guards
            .get(owner)
            .is_some_and(|slot| slot.generation == registration)
        {
            guards.remove(owner);
            tracing::warn!(plugin = %owner, "admission guard unregistered");
            true
        } else {
            false
        }
    }

    pub fn report_missing(&self, routes: &DomainRouter) {
        let guards = read(&self.guards);
        for namespace in routes
            .list_all()
            .into_iter()
            .flat_map(|(_, config)| config.configured_admission_guards())
        {
            if !guards.contains_key(&namespace) {
                tracing::error!(
                    namespace = %namespace,
                    "configured admission guard is not registered; destinations requiring it will refuse players"
                );
            }
        }
    }

    pub async fn authorize(
        &self,
        session: &PlayerSession,
        server: &ServerId,
        config: &Arc<ServerConfig>,
        routes: &DomainRouter,
        cancel: &CancellationToken,
        stage: AdmissionStage,
    ) -> Result<Authorization, Component> {
        let profile = session.profile();
        let namespaces = config.configured_admission_guards();
        if namespaces.is_empty() {
            return Ok(Authorization::Admitted(Admission {
                server: server.clone(),
                config: Arc::clone(config),
                guards: Vec::new(),
            }));
        }
        let mut admitted_guards = Vec::new();
        for namespace in namespaces {
            let (generation, guard) = {
                let guards = read(&self.guards);
                let Some(slot) = guards.get(&namespace) else {
                    tracing::warn!(namespace = %namespace, server = %server, "required admission guard is missing");
                    return Err(Component::text(UNAVAILABLE));
                };
                (slot.generation, Arc::clone(&slot.guard))
            };
            let requirements = guard.requirements();
            if requirements.client_only
                && config.proxy_mode != infrarust_config::ProxyMode::ClientOnly
            {
                tracing::warn!(namespace = %namespace, server = %server, "admission guard requires client-only mode");
                return Err(Component::text(UNAVAILABLE));
            }
            let authenticated_uuid = session.authenticated_uuid();
            if requirements.authenticated_identity && authenticated_uuid.is_none() {
                return Err(Component::text(UNVERIFIED));
            }
            let uuid = authenticated_uuid.unwrap_or(profile.uuid);
            let request = AdmissionRequest::new(
                profile.username.clone(),
                uuid,
                authenticated_uuid.is_some(),
                server.clone(),
                config.admission_policy(&namespace),
                stage,
            );
            match self.ask(Arc::clone(&guard), request, cancel).await {
                Some(AdmissionDecision::Allow) => admitted_guards.push((namespace, generation)),
                Some(AdmissionDecision::Deny { reason }) => {
                    return Err(Component::text(
                        reason.unwrap_or_else(|| UNAVAILABLE.to_owned()),
                    ));
                }
                Some(AdmissionDecision::Hold { handler }) => {
                    let Some(authenticated_uuid) = authenticated_uuid else {
                        tracing::warn!(namespace = %namespace, server = %server, "admission guard requested a hold for an unverified identity");
                        return Err(Component::text(UNVERIFIED));
                    };
                    self.confirm_provider(&namespace, generation)?;
                    self.confirm_route(server, config, routes)?;
                    return Ok(Authorization::Hold {
                        namespace,
                        handler,
                        authenticated_uuid,
                    });
                }
                Some(_) => return Err(Component::text(UNAVAILABLE)),
                None => return Err(Component::text(UNAVAILABLE)),
            }
        }
        self.confirm_route(server, config, routes)?;
        for (namespace, generation) in &admitted_guards {
            self.confirm_provider(namespace, *generation)?;
        }
        Ok(Authorization::Admitted(Admission {
            server: server.clone(),
            config: Arc::clone(config),
            guards: admitted_guards,
        }))
    }

    pub fn confirm(&self, admission: &Admission, routes: &DomainRouter) -> Result<(), Component> {
        if admission.guards.is_empty() {
            return Ok(());
        }
        self.confirm_route(&admission.server, &admission.config, routes)?;
        if admission.config.configured_admission_guards().len() != admission.guards.len() {
            return Err(Component::text(UNAVAILABLE));
        }
        for (namespace, generation) in &admission.guards {
            self.confirm_provider(namespace, *generation)?;
        }
        Ok(())
    }

    pub fn hold_context(
        namespace: String,
        handler: String,
        server: ServerId,
        authenticated_uuid: Uuid,
    ) -> LimboEntryContext {
        LimboEntryContext::AdmissionGuard {
            namespace,
            handler,
            target_server: server,
            authenticated_uuid,
        }
    }

    fn confirm_route(
        &self,
        server: &ServerId,
        config: &Arc<ServerConfig>,
        routes: &DomainRouter,
    ) -> Result<(), Component> {
        if routes
            .find_route_by_server_id(server.as_str())
            .is_some_and(|(current, _)| Arc::ptr_eq(&current, config))
        {
            Ok(())
        } else {
            Err(Component::text(UNAVAILABLE))
        }
    }

    fn confirm_provider(
        &self,
        namespace: &str,
        generation: AdmissionRegistration,
    ) -> Result<(), Component> {
        if read(&self.guards)
            .get(namespace)
            .is_some_and(|slot| slot.generation == generation)
        {
            Ok(())
        } else {
            Err(Component::text(UNAVAILABLE))
        }
    }

    async fn ask(
        &self,
        guard: Arc<dyn AdmissionGuard>,
        request: AdmissionRequest,
        cancel: &CancellationToken,
    ) -> Option<AdmissionDecision> {
        let mut task = tokio::spawn(async move { guard.authorize(request).await });
        let abort = task.abort_handle();
        tokio::select! {
            () = cancel.cancelled() => { abort.abort(); None }
            joined = tokio::time::timeout(TIMEOUT, &mut task) => match joined {
                Ok(Ok(Ok(decision))) => Some(decision),
                Ok(Ok(Err(error))) => {
                    tracing::warn!(%error, "admission guard failed");
                    None
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, "admission guard panicked");
                    None
                }
                Err(_) => {
                    abort.abort();
                    tracing::warn!(timeout = ?TIMEOUT, "admission guard timed out");
                    None
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use infrarust_api::error::ServiceError;
    use infrarust_api::event::BoxFuture;
    use infrarust_api::services::AdmissionRequirements;
    use infrarust_api::types::{GameProfile, PlayerId, ProtocolVersion};
    use tokio::sync::mpsc;

    use super::*;
    use crate::loadbalancer::BackendLoad;
    use crate::provider::ProviderId;

    struct Fixed {
        decision: Option<AdmissionDecision>,
        requirements: AdmissionRequirements,
        seen: std::sync::Mutex<Vec<AdmissionRequest>>,
    }

    impl Fixed {
        fn new(decision: Option<AdmissionDecision>) -> Arc<Self> {
            Self::with(decision, AdmissionRequirements::new(true, false))
        }
        fn with(
            decision: Option<AdmissionDecision>,
            requirements: AdmissionRequirements,
        ) -> Arc<Self> {
            Arc::new(Self {
                decision,
                requirements,
                seen: std::sync::Mutex::default(),
            })
        }
    }

    impl AdmissionGuard for Fixed {
        fn requirements(&self) -> AdmissionRequirements {
            self.requirements
        }
        fn authorize(
            &self,
            request: AdmissionRequest,
        ) -> BoxFuture<'_, Result<AdmissionDecision, ServiceError>> {
            self.seen.lock().unwrap().push(request);
            let decision = self.decision.clone();
            Box::pin(async move {
                decision.ok_or_else(|| ServiceError::Internal("guard failed".into()))
            })
        }
    }

    struct Hangs;
    impl AdmissionGuard for Hangs {
        fn authorize(
            &self,
            _request: AdmissionRequest,
        ) -> BoxFuture<'_, Result<AdmissionDecision, ServiceError>> {
            Box::pin(std::future::pending())
        }
    }

    fn config(extra: &str) -> ServerConfig {
        toml::from_str(&format!(
            "name = \"vault\"\ndomains = [\"vault.test\"]\naddresses = [\"127.0.0.1:25566\"]\n{extra}"
        ))
        .unwrap()
    }

    fn router(config: ServerConfig) -> (DomainRouter, Arc<ServerConfig>) {
        let router = DomainRouter::new();
        router.add(ProviderId::file("vault"), config);
        let config = router.find_by_server_id("vault").unwrap();
        (router, config)
    }

    fn session(verified: bool) -> Arc<PlayerSession> {
        let uuid = Uuid::from_u128(7);
        let (tx, _rx) = mpsc::channel(4);
        PlayerSession::builder(
            PlayerId::new(1),
            GameProfile {
                uuid,
                username: "Steve".into(),
                properties: vec![],
            },
            ProtocolVersion::new(767),
            "127.0.0.1:1".parse().unwrap(),
            tx,
            CancellationToken::new(),
            Arc::new(BackendLoad::new()),
        )
        .authenticated_uuid(verified.then_some(uuid))
        .build()
    }

    async fn run(
        service: &AdmissionService,
        verified: bool,
        router: &DomainRouter,
        config: &Arc<ServerConfig>,
    ) -> Result<Authorization, Component> {
        service
            .authorize(
                &session(verified),
                &ServerId::new("vault"),
                config,
                router,
                &CancellationToken::new(),
                AdmissionStage::InitialConnection,
            )
            .await
    }

    const GUARDED: &str = "proxy_mode = \"client_only\"\nadmission_guards = [\"acme\"]\n";

    #[test]
    fn registering_twice_is_refused_until_the_first_is_unregistered() {
        let service = AdmissionService::default();
        let first = service.register("acme", Fixed::new(None)).unwrap();
        assert!(matches!(
            service.register("acme", Fixed::new(None)),
            Err(ProviderRejected::AlreadyRegistered { .. })
        ));
        assert!(!service.unregister("acme", AdmissionRegistration(999)));
        assert!(service.unregister("acme", first));
        assert!(service.register("acme", Fixed::new(None)).is_ok());
    }

    #[tokio::test]
    async fn an_unguarded_server_admits_without_a_guard() {
        let (router, config) = router(config(""));
        let result = run(&AdmissionService::default(), false, &router, &config).await;
        assert!(matches!(result, Ok(Authorization::Admitted(_))));
    }

    #[tokio::test]
    async fn a_missing_guard_refuses() {
        let (router, config) = router(config(GUARDED));
        let result = run(&AdmissionService::default(), true, &router, &config).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn allow_admits_and_passes_the_namespaced_policy() {
        let service = AdmissionService::default();
        let guard = Fixed::new(Some(AdmissionDecision::Allow));
        service.register("acme", guard.clone()).unwrap();
        let (router, config) = router(config(&format!(
            "{GUARDED}[admission_policies.acme]\nroles = [\"vip\"]\n"
        )));
        let result = run(&service, true, &router, &config).await.unwrap();
        let Authorization::Admitted(admission) = result else {
            panic!("expected admission");
        };
        assert!(service.confirm(&admission, &router).is_ok());
        let seen = guard.seen.lock().unwrap();
        assert_eq!(seen[0].policy, serde_json::json!({"roles": ["vip"]}));
        assert!(seen[0].identity_verified);
        assert_eq!(seen[0].stage, AdmissionStage::InitialConnection);
    }

    #[tokio::test]
    async fn deny_reports_the_guard_reason() {
        let service = AdmissionService::default();
        service
            .register(
                "acme",
                Fixed::new(Some(AdmissionDecision::Deny {
                    reason: Some("not whitelisted".into()),
                })),
            )
            .unwrap();
        let (router, config) = router(config(GUARDED));
        let Err(reason) = run(&service, true, &router, &config).await else {
            panic!("expected a refusal");
        };
        assert_eq!(format!("{reason:?}").contains("not whitelisted"), true);
    }

    #[tokio::test]
    async fn hold_returns_the_handler_and_verified_uuid() {
        let service = AdmissionService::default();
        service
            .register(
                "acme",
                Fixed::new(Some(AdmissionDecision::Hold {
                    handler: "acme-link".into(),
                })),
            )
            .unwrap();
        let (router, config) = router(config(GUARDED));
        match run(&service, true, &router, &config).await.unwrap() {
            Authorization::Hold {
                namespace,
                handler,
                authenticated_uuid,
            } => {
                assert_eq!(namespace, "acme");
                assert_eq!(handler, "acme-link");
                assert_eq!(authenticated_uuid, Uuid::from_u128(7));
            }
            Authorization::Admitted(_) => panic!("expected a hold"),
        }
    }

    #[tokio::test]
    async fn a_hold_for_an_unverified_identity_is_refused() {
        let service = AdmissionService::default();
        let requirements = AdmissionRequirements::new(false, false);
        service
            .register(
                "acme",
                Fixed::with(
                    Some(AdmissionDecision::Hold {
                        handler: "acme-link".into(),
                    }),
                    requirements,
                ),
            )
            .unwrap();
        let (router, config) = router(config(GUARDED));
        assert!(run(&service, false, &router, &config).await.is_err());
    }

    #[tokio::test]
    async fn a_guard_needing_an_authenticated_identity_refuses_offline_players() {
        let service = AdmissionService::default();
        let guard = Fixed::new(Some(AdmissionDecision::Allow));
        service.register("acme", guard.clone()).unwrap();
        let (router, config) = router(config(GUARDED));
        assert!(run(&service, false, &router, &config).await.is_err());
        assert!(guard.seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_client_only_guard_refuses_other_proxy_modes() {
        let service = AdmissionService::default();
        let guard = Fixed::with(
            Some(AdmissionDecision::Allow),
            AdmissionRequirements::new(true, true),
        );
        service.register("acme", guard.clone()).unwrap();
        let (router, config) = router(config("admission_guards = [\"acme\"]\n"));
        assert!(run(&service, true, &router, &config).await.is_err());
        assert!(guard.seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failing_guard_refuses() {
        let service = AdmissionService::default();
        service.register("acme", Fixed::new(None)).unwrap();
        let (router, config) = router(config(GUARDED));
        assert!(run(&service, true, &router, &config).await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_guard_that_never_answers_times_out() {
        let service = AdmissionService::default();
        service.register("acme", Arc::new(Hangs)).unwrap();
        let (router, config) = router(config(GUARDED));
        assert!(run(&service, true, &router, &config).await.is_err());
    }

    #[tokio::test]
    async fn confirm_fails_after_the_guard_is_replaced() {
        let service = AdmissionService::default();
        let registration = service
            .register("acme", Fixed::new(Some(AdmissionDecision::Allow)))
            .unwrap();
        let (router, config) = router(config(GUARDED));
        let Ok(Authorization::Admitted(admission)) = run(&service, true, &router, &config).await
        else {
            panic!("expected admission");
        };
        service.unregister("acme", registration);
        assert!(service.confirm(&admission, &router).is_err());
        service
            .register("acme", Fixed::new(Some(AdmissionDecision::Allow)))
            .unwrap();
        assert!(
            service.confirm(&admission, &router).is_err(),
            "a re-registered guard is a different generation"
        );
    }

    #[tokio::test]
    async fn confirm_fails_after_the_route_changes() {
        let service = AdmissionService::default();
        service
            .register("acme", Fixed::new(Some(AdmissionDecision::Allow)))
            .unwrap();
        let (router, config) = router(config(GUARDED));
        let Ok(Authorization::Admitted(admission)) = run(&service, true, &router, &config).await
        else {
            panic!("expected admission");
        };
        router.update(ProviderId::file("vault"), self::config(GUARDED));
        assert!(service.confirm(&admission, &router).is_err());
    }
}
