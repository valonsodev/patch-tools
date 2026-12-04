//! Shared model for patched APKs reported by an execute run and the outcome of
//! the follow-up step applied to each — copying (`--save`) or installing
//! (`--install`). Both flows parse the same engine events and track the same
//! per-APK state; only the follow-up action and the rendered summary differ.

use crate::types::{DaemonResponse, EngineEvent, daemon_response, engine_event};
use anyhow::{Result, bail};

/// Result of the follow-up action (copy or install) applied to one APK.
pub(crate) enum Outcome {
    NotAttempted,
    Succeeded(String),
    Failed(String),
}

/// A patched APK the engine reported, plus the outcome of the follow-up step.
pub(crate) struct SavedApk {
    pub(crate) apk_id: String,
    pub(crate) apk_label: String,
    pub(crate) item_id: Option<String>,
    /// Path the engine wrote the patched APK to; `None` if the engine's save failed.
    pub(crate) path: Option<String>,
    pub(crate) save_error: Option<String>,
    pub(crate) outcome: Outcome,
}

impl SavedApk {
    fn from_event(event: &EngineEvent) -> Option<Self> {
        match event.kind_ref() {
            engine_event::Kind::PatchedApkSaved(payload) => Some(Self {
                apk_label: payload
                    .apk_label
                    .clone()
                    .unwrap_or_else(|| payload.apk_id.clone()),
                apk_id: payload.apk_id.clone(),
                item_id: payload.item_id.clone(),
                path: Some(payload.apk_path.clone()),
                save_error: None,
                outcome: Outcome::NotAttempted,
            }),
            engine_event::Kind::PatchedApkSaveFailed(payload) => Some(Self {
                apk_label: payload
                    .apk_label
                    .clone()
                    .unwrap_or_else(|| payload.apk_id.clone()),
                apk_id: payload.apk_id.clone(),
                item_id: payload.item_id.clone(),
                path: None,
                save_error: Some(payload.error.clone()),
                outcome: Outcome::NotAttempted,
            }),
            _ => None,
        }
    }

    /// The engine successfully wrote this APK, so the follow-up step can run.
    pub(crate) fn save_succeeded(&self) -> bool {
        self.path.is_some() && self.save_error.is_none()
    }

    pub(crate) fn has_failure(&self) -> bool {
        self.save_error.is_some() || matches!(self.outcome, Outcome::Failed(_))
    }
}

/// Extract the patched-APK events from an execute response. `action` names the
/// caller ("save"/"install") for error messages.
pub(crate) fn collect_saved_apks(response: &DaemonResponse, action: &str) -> Result<Vec<SavedApk>> {
    match response.kind_ref()? {
        daemon_response::Kind::ExecutionResult(payload) => Ok(payload
            .events
            .iter()
            .filter_map(SavedApk::from_event)
            .collect()),
        daemon_response::Kind::Error(payload) => bail!(
            "failed to read execute response for {action}: {}",
            payload.message
        ),
        _ => bail!("unexpected daemon response while reading execute result for {action}"),
    }
}

/// Whether any APK's engine-side save succeeded (i.e. the follow-up is worth running).
pub(crate) fn any_save_succeeded(apks: &[SavedApk]) -> bool {
    apks.iter().any(SavedApk::save_succeeded)
}

pub(crate) fn success_count(apks: &[SavedApk]) -> usize {
    apks.iter()
        .filter(|apk| matches!(apk.outcome, Outcome::Succeeded(_)))
        .count()
}

pub(crate) fn failure_count(apks: &[SavedApk]) -> usize {
    apks.iter().filter(|apk| apk.has_failure()).count()
}

/// Whether the overall workflow failed: an early workflow error, or any APK failing.
pub(crate) fn has_failures(apks: &[SavedApk], workflow_error: Option<&str>) -> bool {
    workflow_error.is_some() || apks.iter().any(SavedApk::has_failure)
}
