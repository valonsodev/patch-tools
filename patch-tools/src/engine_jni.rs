use crate::types::{
    ApkIdentity, ApkStatus, EngineEvent, ExecutionResultResponse, MethodData, MethodDataList,
    engine_event,
};
use anyhow::{Context, Result};
use jni::objects::{Global, JByteArray, JObject, JString, JValue};
use jni::strings::JNIString;
use jni::{Env, InitArgsBuilder, JavaVM, jni_sig, jni_str};
use prost::Message;
use std::io::{BufWriter, Write};
use tempfile::{Builder, NamedTempFile};

/// Decompressed at startup and written to a tempfile so the JVM can load it
/// via classpath — `HotSpot` needs a real path and `URLClassLoader`-from-
/// bytes would require Java-side glue.
const ENGINE_JAR_ZST: &[u8] = include_bytes!(env!("MORPHE_ENGINE_JAR_ZST"));

pub struct EngineJni {
    jvm: JavaVM,
    facade: Global<JObject<'static>>,
    _engine_jar: NamedTempFile,
}

impl EngineJni {
    pub fn new() -> Result<Self> {
        let mut engine_jar = Builder::new()
            .prefix("morphe-engine-")
            .suffix(".jar")
            .tempfile()
            .context("failed to create temp engine JAR")?;
        {
            let mut writer = BufWriter::new(engine_jar.as_file_mut());
            zstd::stream::copy_decode(ENGINE_JAR_ZST, &mut writer)
                .context("failed to decompress embedded engine JAR")?;
            writer
                .flush()
                .context("failed to flush embedded engine JAR")?;
        }

        let jar = engine_jar.path().display().to_string();
        let classpath = format!("-Djava.class.path={jar}");

        // KotlinJars.getLib() scans for individual JARs by name or via
        // Thread.contextClassLoader (null on JNI-attached threads → NPE).
        // Setting these properties bypasses the scan entirely.
        let props: Vec<String> = [
            "kotlin.java.stdlib.jar",
            "kotlin.java.runtime.jar",
            "kotlin.java.reflect.jar",
            "kotlin.script.runtime.jar",
            "kotlin.compiler.classpath",
            "kotlin.script.classpath",
        ]
        .iter()
        .map(|key| format!("-D{key}={jar}"))
        .collect();

        let mut builder = InitArgsBuilder::new()
            .version(jni::JNIVersion::V1_8)
            .option(&classpath);
        for prop in &props {
            builder = builder.option(prop);
        }

        // Allow users to override or extend JVM args via env (e.g. -Xmx, -Xss).
        // Tokens are split on whitespace; default is `-Xmx4g`.
        let raw_opts = std::env::var("MORPHE_JAVA_OPTS").unwrap_or_else(|_| "-Xmx4g".to_string());
        let user_opts: Vec<String> = raw_opts.split_whitespace().map(str::to_owned).collect();
        for opt in &user_opts {
            builder = builder.option(opt);
        }

        let jvm_args = builder.build().context("failed to build JVM args")?;

        let jvm = JavaVM::new(jvm_args).context("failed to create JVM")?;

        let facade = {
            jvm.attach_current_thread(|env| -> Result<_> {
                let cls = env
                    .find_class(jni_str!("dev/valonso/tools/engine/jni/JniFacade"))
                    .context("JniFacade class not found")?;
                let local = env
                    .new_object(&cls, jni_sig!("()V"), &[])
                    .context("failed to create JniFacade")?;
                env.new_global_ref(local)
                    .context("failed to create global ref")
            })
            .context("failed to attach thread")?
        };

        Ok(Self {
            jvm,
            facade,
            _engine_jar: engine_jar,
        })
    }

    pub fn load_apk(&self, path: &str) -> Result<Option<ApkIdentity>> {
        self.call_bytes_1("loadApkProto", path)?
            .map(|bytes| decode_message(&bytes, "deserialize ApkIdentity"))
            .transpose()
    }

    pub fn unload_apk(&self, apk_id: &str) -> Result<()> {
        self.with_env(|env| {
            let arg = env
                .new_string(apk_id)
                .context("failed to create Java string")?;
            env.call_method(
                &self.facade,
                jni_str!("unloadApk"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&arg)],
            )
            .context("unloadApk call failed")?;
            Ok(())
        })
    }

    pub fn get_apk_status(&self, apk_id: &str) -> Result<ApkStatus> {
        let bytes = self
            .call_bytes_1("getApkStatusProto", apk_id)?
            .context("getApkStatusProto returned null")?;
        decode_message(&bytes, "deserialize apk status")
    }

    pub fn get_method_smali(&self, apk_id: &str, method_id: &str) -> Result<Option<String>> {
        self.with_env(|env| {
            let apk = env
                .new_string(apk_id)
                .context("failed to create Java string")?;
            let method = env
                .new_string(method_id)
                .context("failed to create Java string")?;
            let result = env
                .call_method(
                    &self.facade,
                    jni_str!("getMethodSmali"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&apk), JValue::Object(&method)],
                )
                .context("getMethodSmali call failed")?
                .into_object()
                .context("expected object return")?;
            object_to_string(env, result)
        })
    }

    pub fn get_apk_method_data(&self, apk_id: &str) -> Result<Vec<MethodData>> {
        let bytes = self
            .call_bytes_1("getApkMethodDataProto", apk_id)?
            .context("getApkMethodDataProto returned null")?;
        let method_data = decode_message::<MethodDataList>(&bytes, "deserialize method data list")?;
        validate_method_data(&method_data.items)?;
        Ok(method_data.items)
    }

    pub fn evaluate_script(
        &self,
        script_path: &str,
        fingerprint_result_cap: i32,
        save_patched_apks: bool,
    ) -> Result<ExecutionResultResponse> {
        let bytes = self.call_bytes_3(
            "evaluateScriptProto",
            script_path,
            fingerprint_result_cap,
            save_patched_apks,
        )?;
        let execution_result = decode_message::<ExecutionResultResponse>(
            &bytes,
            "deserialize execution result response",
        )?;
        validate_engine_events(&execution_result.events)?;
        Ok(execution_result)
    }

    fn close(&self) -> Result<()> {
        self.with_env(|env| {
            env.call_method(&self.facade, jni_str!("close"), jni_sig!("()V"), &[])
                .context("close call failed")?;
            Ok(())
        })
    }

    /// Attach the current thread to the JVM and run `f` with the JNI environment.
    fn with_env<T>(&self, f: impl FnOnce(&mut Env) -> Result<T>) -> Result<T> {
        self.jvm
            .attach_current_thread(f)
            .context("failed to attach JVM thread")
    }

    /// Call a facade method taking one `String` and returning a `byte[]` (or `null`).
    fn call_bytes_1(&self, method: &str, arg: &str) -> Result<Option<Vec<u8>>> {
        self.with_env(|env| {
            let arg = env
                .new_string(arg)
                .context("failed to create Java string")?;
            let result = env
                .call_method(
                    &self.facade,
                    JNIString::new(method),
                    jni_sig!("(Ljava/lang/String;)[B"),
                    &[JValue::Object(&arg)],
                )
                .with_context(|| format!("{method} call failed"))?
                .into_object()
                .context("expected object return")?;
            object_to_bytes(env, result)
        })
    }

    /// Call a facade method taking `(String, int, boolean)` and returning a non-null `byte[]`.
    fn call_bytes_3(&self, method: &str, arg: &str, number: i32, flag: bool) -> Result<Vec<u8>> {
        self.with_env(|env| {
            let arg = env
                .new_string(arg)
                .context("failed to create Java string")?;
            let result = env
                .call_method(
                    &self.facade,
                    JNIString::new(method),
                    jni_sig!("(Ljava/lang/String;IZ)[B"),
                    &[
                        JValue::Object(&arg),
                        JValue::Int(number),
                        JValue::Bool(flag),
                    ],
                )
                .with_context(|| format!("{method} call failed"))?
                .into_object()
                .context("expected object return")?;
            object_to_bytes(env, result)?.with_context(|| format!("{method} returned null"))
        })
    }
}

/// Convert a JNI method result into owned bytes, mapping Java `null` to `None`.
fn object_to_bytes(env: &mut Env, object: JObject) -> Result<Option<Vec<u8>>> {
    if object.is_null() {
        return Ok(None);
    }
    let bytes = JByteArray::cast_local(env, object).context("expected byte array")?;
    env.convert_byte_array(&bytes)
        .map(Some)
        .context("failed to convert Java byte array")
}

/// Convert a JNI method result into an owned `String`, mapping Java `null` to `None`.
fn object_to_string(env: &mut Env, object: JObject) -> Result<Option<String>> {
    if object.is_null() {
        return Ok(None);
    }
    let string = JString::cast_local(env, object).context("expected string")?;
    string
        .try_to_string(env)
        .map(Some)
        .context("failed to convert Java string")
}

impl Drop for EngineJni {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn decode_message<M>(bytes: &[u8], context: &str) -> Result<M>
where
    M: Message + Default,
{
    M::decode(bytes).with_context(|| context.to_string())
}

fn validate_method_data(methods: &[MethodData]) -> Result<()> {
    for (method_index, method) in methods.iter().enumerate() {
        method
            .info
            .as_ref()
            .with_context(|| format!("method data[{method_index}] missing info"))?;
        let features = method
            .features
            .as_ref()
            .with_context(|| format!("method data[{method_index}] missing features"))?;
        features
            .signature
            .as_ref()
            .with_context(|| format!("method data[{method_index}] missing signature"))?;
        for (instruction_index, instruction) in features.instructions.iter().enumerate() {
            instruction.kind.as_ref().with_context(|| {
                format!("method data[{method_index}] instruction[{instruction_index}] missing kind")
            })?;
        }
    }

    Ok(())
}

fn validate_engine_events(events: &[EngineEvent]) -> Result<()> {
    for (event_index, event) in events.iter().enumerate() {
        match event
            .kind
            .as_ref()
            .with_context(|| format!("engine event[{event_index}] missing kind"))?
        {
            engine_event::Kind::ItemResult(item_result) => {
                let result = item_result.result.as_ref().with_context(|| {
                    format!("engine event[{event_index}] item_result missing result")
                })?;
                result.kind.as_ref().with_context(|| {
                    format!("engine event[{event_index}] item_result result missing kind")
                })?;
            }
            engine_event::Kind::RunCompleted(_)
            | engine_event::Kind::RunFailed(_)
            | engine_event::Kind::ScriptOutput(_)
            | engine_event::Kind::PatchedApkSaved(_)
            | engine_event::Kind::PatchedApkSaveFailed(_) => {}
        }
    }

    Ok(())
}
