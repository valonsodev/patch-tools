use crate::daemon;
use crate::types::{CommonFingerprintTargetSelector, DaemonRequest, DaemonResponse};
use anyhow::{Context, Result};
use interprocess::local_socket::{
    GenericFilePath, ToFsName,
    tokio::{Stream, prelude::*},
};
use std::path::Path;

/// Thin local-socket client that connects to the morphe-daemon.
pub struct DaemonClient {
    stream: Stream,
}

/// Generate an async client method that forwards to `DaemonRequest::$req(...)` via `self.send`.
macro_rules! client_method {
    ($name:ident($($arg:ident: $ty:ty),*) => $req:ident) => {
        pub async fn $name(&mut self, $($arg: $ty),*) -> Result<DaemonResponse> {
            self.send(DaemonRequest::$req($($arg),*)).await
        }
    };
}

impl DaemonClient {
    pub async fn connect(socket_path: &Path) -> Result<Self> {
        let name = socket_path
            .to_fs_name::<GenericFilePath>()
            .with_context(|| {
                format!(
                    "failed to convert socket path to local-socket name: {}",
                    socket_path.display(),
                )
            })?;
        let stream = Stream::connect(name).await.with_context(|| {
            format!(
                "failed to connect to daemon at {}. Is it running?",
                socket_path.display(),
            )
        })?;

        Ok(Self { stream })
    }

    client_method!(load_apk(path: &str) => load_apk);
    client_method!(unload_apk(apk_selector: Option<String>) => unload_apk);
    client_method!(execute(script_path: &str, cap: Option<u32>, save_patched_apks: bool) => execute);
    client_method!(generate_fingerprint(apk_selector: Option<String>, method_id: &str, limit: Option<u32>) => generate_fingerprint);
    client_method!(generate_class_fingerprint(apk_selector: Option<String>, class_id: &str, limit: Option<u32>) => generate_class_fingerprint);
    client_method!(generate_common_fingerprint(targets: Vec<CommonFingerprintTargetSelector>, limit: Option<u32>) => generate_common_fingerprint);
    client_method!(search_methods(query: &str, limit: Option<u32>) => search_methods);
    client_method!(map_method(old_apk_selector: &str, method_id: &str, new_apk_selector: &str, limit: Option<u32>) => map_method);
    client_method!(get_method_smali(apk_selector: Option<String>, method_id: &str) => get_method_smali);
    client_method!(status() => status);
    client_method!(stop() => stop);

    async fn send(&mut self, request: DaemonRequest) -> Result<DaemonResponse> {
        // `&Stream` implements `AsyncRead` and `AsyncWrite`; frames are
        // length-prefixed, so no read buffering is needed.
        let mut stream = &self.stream;
        daemon::write_request(&mut stream, &request).await?;
        daemon::read_response(&mut stream)
            .await?
            .context("daemon closed connection before sending a response")
    }
}
