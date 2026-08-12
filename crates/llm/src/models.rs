//! `GET {endpoint}/v1/models` for the `/model` popup.

use serde::Deserialize;
use snorlax_core::{ANTHROPIC_VERSION, LlmConfig, ModelInfo};

use crate::error::LlmError;

/// List models the endpoint offers.
///
/// cliproxyapi may not implement this route; on any failure the caller should fall back to
/// [`fallback_models`] rather than showing an error.
pub async fn list_models(config: &LlmConfig) -> Result<Vec<ModelInfo>, LlmError> {
    // Cheap and idempotent; makes this usable even before any `LlmClient` has been built.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let url = config.models_url();
    let http = reqwest::Client::builder()
        .build()
        .map_err(|e| LlmError::Tls(e.to_string()))?;

    let response = http
        .get(&url)
        .header("x-api-key", config.api_key_header())
        .header("anthropic-version", ANTHROPIC_VERSION)
        .send()
        .await
        .map_err(|source| LlmError::Transport {
            endpoint: url.clone(),
            source,
        })?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(LlmError::Status {
            status: status.as_u16(),
            body,
        });
    }

    #[derive(Deserialize)]
    struct ModelsResponse {
        #[serde(default)]
        data: Vec<ModelEntry>,
    }
    #[derive(Deserialize)]
    struct ModelEntry {
        id: String,
        #[serde(default)]
        display_name: Option<String>,
    }

    let parsed: ModelsResponse = response
        .json()
        .await
        .map_err(|source| LlmError::Transport {
            endpoint: url,
            source,
        })?;

    Ok(parsed
        .data
        .into_iter()
        .map(|entry| ModelInfo {
            id: entry.id,
            display_name: entry.display_name,
        })
        .collect())
}

/// The configured fallback list, plus the current model if it is missing from it.
#[must_use]
pub fn fallback_models(config: &LlmConfig) -> Vec<ModelInfo> {
    let mut models: Vec<ModelInfo> = config.models.iter().cloned().map(ModelInfo::new).collect();
    if !models.iter().any(|m| m.id == config.model) {
        models.push(ModelInfo::new(config.model.clone()));
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_models_includes_the_configured_model_even_if_absent_from_the_list() {
        let config = LlmConfig {
            models: vec!["claude-opus-5".into()],
            ..LlmConfig::default()
        };
        let models = fallback_models(&config);
        assert!(models.iter().any(|m| m.id == "claude-opus-5"));
        assert!(models.iter().any(|m| m.id == config.model));
    }

    #[test]
    fn fallback_models_does_not_duplicate_the_current_model() {
        let config = LlmConfig {
            models: vec![snorlax_core::DEFAULT_MODEL.to_string()],
            ..LlmConfig::default()
        };
        let models = fallback_models(&config);
        assert_eq!(models.iter().filter(|m| m.id == config.model).count(), 1);
    }

    #[test]
    fn fallback_models_on_an_empty_list_is_just_the_current_model() {
        let config = LlmConfig::default();
        let models = fallback_models(&config);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, config.model);
    }

    #[tokio::test]
    async fn list_models_reports_transport_failure_when_nothing_is_listening() {
        // No server on this port; exercises the Transport error path without a mock server dep.
        let config = LlmConfig {
            endpoint: "http://127.0.0.1:1/v1/messages".to_string(),
            ..LlmConfig::default()
        };
        let result = list_models(&config).await;
        assert!(matches!(result, Err(LlmError::Transport { .. })));
    }
}
