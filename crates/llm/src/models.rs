//! `GET {endpoint}/v1/models` for the `/model` popup.

use snorlax_core::{LlmConfig, ModelInfo};

use crate::error::LlmError;

/// List models the endpoint offers.
///
/// cliproxyapi may not implement this route; on any failure the caller should fall back to
/// [`fallback_models`] rather than showing an error.
pub async fn list_models(config: &LlmConfig) -> Result<Vec<ModelInfo>, LlmError> {
    let _ = config;
    todo!("GET config.models_url(), parse the data array of id + display_name")
}

/// The configured fallback list, plus the current model if it is missing from it.
#[must_use]
pub fn fallback_models(config: &LlmConfig) -> Vec<ModelInfo> {
    let _ = config;
    todo!("map config.models into ModelInfo, ensuring config.model is present")
}
