//! Plugin registry trait — read-only view of loaded plugins.

use crate::plugin::{PluginMetadata, PluginRuntimeStatus, PluginState};
use crate::{BoxFuture, error::PluginError};

#[derive(Debug, Clone)]
pub struct PluginInfo {
    pub metadata: PluginMetadata,
    pub state: PluginState,
    pub runtime: Option<PluginRuntimeStatus>,
}

impl PluginInfo {
    pub fn id(&self) -> &str {
        &self.metadata.id
    }
}

/// Read-only view of all loaded plugins.
pub trait PluginRegistry: Send + Sync + crate::__sealed::Sealed {
    fn list_plugin_info(&self) -> Vec<PluginInfo>;
    fn plugin_info(&self, id: &str) -> Option<PluginInfo>;

    fn plugin_admin_data<'a>(
        &'a self,
        id: &'a str,
    ) -> BoxFuture<'a, Result<serde_json::Value, PluginError>> {
        Box::pin(async move {
            Err(PluginError::from(format!(
                "plugin dashboard data unavailable: {id}"
            )))
        })
    }

    fn is_loaded(&self, id: &str) -> bool {
        self.plugin_info(id).is_some()
    }
}
