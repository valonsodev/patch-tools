use crate::saved_apk::{self, SavedApk};

#[derive(Default)]
pub(super) struct InstallSummary {
    pub(super) apks: Vec<SavedApk>,
    pub(super) resolved_device: Option<String>,
    pub(super) current_user: Option<u32>,
    pub(super) workflow_error: Option<String>,
}

impl InstallSummary {
    pub(super) fn from_saved_apks(saved_apks: Vec<SavedApk>) -> Self {
        Self {
            apks: saved_apks,
            ..Self::default()
        }
    }

    pub(super) fn has_saved_apks(&self) -> bool {
        saved_apk::any_save_succeeded(&self.apks)
    }

    pub(super) fn has_failures(&self) -> bool {
        saved_apk::has_failures(&self.apks, self.workflow_error.as_deref())
    }

    pub(super) fn success_count(&self) -> usize {
        saved_apk::success_count(&self.apks)
    }

    pub(super) fn failure_count(&self) -> usize {
        saved_apk::failure_count(&self.apks)
    }
}
