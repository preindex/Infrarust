use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};

use crate::dto::plugin::PluginResponse;
use crate::error::ApiError;
use crate::response::{ApiResponse, ok};
use crate::state::ApiState;
use serde_json::Value;

pub async fn list(
    State(state): State<Arc<ApiState>>,
) -> Result<Json<ApiResponse<Vec<PluginResponse>>>, ApiError> {
    let plugins: Vec<PluginResponse> = state
        .plugin_registry
        .list_plugin_info()
        .into_iter()
        .map(PluginResponse::from_info)
        .collect();

    Ok(ok(plugins))
}

pub async fn get(
    State(state): State<Arc<ApiState>>,
    Path(id): Path<String>,
) -> Result<Json<ApiResponse<PluginResponse>>, ApiError> {
    let info = state
        .plugin_registry
        .plugin_info(&id)
        .ok_or_else(|| ApiError::NotFound(format!("Plugin '{id}' not found")))?;

    Ok(ok(PluginResponse::from_info(info)))
}

/// Reads data for the plugin's declared dashboard. This is mounted only in
/// the authenticated route group, like the other plugin endpoints.
pub async fn admin_data(
    State(state): State<Arc<ApiState>>,
    Path(id): Path<String>,
) -> Result<Json<ApiResponse<Value>>, ApiError> {
    let data = fetch_admin_data(state.plugin_registry.as_ref(), &id).await?;
    Ok(ok(data))
}

async fn fetch_admin_data(
    registry: &dyn infrarust_api::services::plugin_registry::PluginRegistry,
    id: &str,
) -> Result<Value, ApiError> {
    let info = registry
        .plugin_info(&id)
        .ok_or_else(|| ApiError::NotFound(format!("Plugin '{id}' not found")))?;
    if info.metadata.admin_page.is_none() {
        return Err(ApiError::NotFound(format!(
            "Plugin '{id}' has no dashboard"
        )));
    }
    let data = registry.plugin_admin_data(&id).await.map_err(|error| {
        tracing::warn!(plugin = %id, %error, "Plugin dashboard read failed");
        ApiError::ServiceUnavailable("Plugin dashboard data is unavailable".into())
    })?;
    let size = serde_json::to_vec(&data)
        .map_err(|_| ApiError::Internal("Plugin dashboard data is invalid".into()))?
        .len();
    if size > 1024 * 1024 {
        return Err(ApiError::Internal(
            "Plugin dashboard data exceeds 1 MiB".into(),
        ));
    }
    Ok(data)
}

#[cfg(test)]
mod dashboard_tests {
    use super::*;
    use infrarust_api::{
        error::PluginError,
        plugin::{PluginAdminPage, PluginMetadata, PluginState},
        services::plugin_registry::{PluginInfo, PluginRegistry},
    };

    struct Registry {
        page: bool,
    }
    impl infrarust_api::__sealed::Sealed for Registry {}
    impl PluginRegistry for Registry {
        fn list_plugin_info(&self) -> Vec<PluginInfo> {
            Vec::new()
        }
        fn plugin_info(&self, id: &str) -> Option<PluginInfo> {
            (id == "sample").then(|| {
                let mut metadata = PluginMetadata::new("sample", "Sample", "1");
                metadata.admin_page = self
                    .page
                    .then(|| PluginAdminPage::new("dashboard", "Sample"));
                PluginInfo {
                    metadata,
                    state: PluginState::Enabled,
                    runtime: None,
                }
            })
        }
        fn plugin_admin_data<'a>(
            &'a self,
            _id: &'a str,
        ) -> infrarust_api::BoxFuture<'a, Result<Value, PluginError>> {
            Box::pin(async { Ok(serde_json::json!({"ready": true})) })
        }
    }

    #[tokio::test]
    async fn dashboard_handler_returns_plugin_data_when_declared() {
        let data = fetch_admin_data(&Registry { page: true }, "sample")
            .await
            .unwrap();
        assert_eq!(data, serde_json::json!({"ready": true}));
    }

    #[tokio::test]
    async fn dashboard_handler_rejects_undeclared_or_missing_plugins() {
        assert!(matches!(
            fetch_admin_data(&Registry { page: false }, "sample").await,
            Err(ApiError::NotFound(_))
        ));
        assert!(matches!(
            fetch_admin_data(&Registry { page: true }, "missing").await,
            Err(ApiError::NotFound(_))
        ));
    }
}
