package dev.valonso.tools.engine.jni

import app.morphe.patcher.extensions.InstructionExtensions.instructionsOrNull
import com.android.tools.smali.dexlib2.AccessFlags
import com.android.tools.smali.dexlib2.Opcode
import com.android.tools.smali.dexlib2.ReferenceType
import com.android.tools.smali.dexlib2.analysis.reflection.util.ReflectionUtils
import com.android.tools.smali.dexlib2.iface.Method
import com.android.tools.smali.dexlib2.iface.instruction.ReferenceInstruction
import com.android.tools.smali.dexlib2.iface.instruction.WideLiteralInstruction
import com.android.tools.smali.dexlib2.iface.reference.FieldReference
import com.android.tools.smali.dexlib2.iface.reference.MethodReference
import com.android.tools.smali.dexlib2.iface.reference.StringReference
import com.android.tools.smali.dexlib2.iface.reference.TypeReference
import dev.valonso.tools.engine.ApkIdentity
import dev.valonso.tools.engine.ClassChangeKind
import dev.valonso.tools.engine.ClassDiff
import dev.valonso.tools.engine.EngineEvent
import dev.valonso.tools.engine.EngineResult
import dev.valonso.tools.engine.EngineRunConfig
import dev.valonso.tools.engine.MatchedMethod
import dev.valonso.tools.engine.MethodChangeKind
import dev.valonso.tools.engine.MethodDiff
import dev.valonso.tools.engine.ResourceChange
import dev.valonso.tools.engine.ResourceChangeKind
import dev.valonso.tools.engine.method.dexToJavaNameWithNestedClasses
import dev.valonso.tools.engine.scripting.MorpheScriptingHost
import dev.valonso.tools.engine.session.EngineSession
import kotlinx.coroutines.runBlocking
import java.io.File
import dev.valonso.tools.engine.proto.ApkIdentity as ApkIdentityProto
import dev.valonso.tools.engine.proto.ApkStatus as ApkStatusProto
import dev.valonso.tools.engine.proto.ClassDiffDto as ClassDiffDtoProto
import dev.valonso.tools.engine.proto.EngineEvent as EngineEventProto
import dev.valonso.tools.engine.proto.EngineEventItemResult as EngineEventItemResultProto
import dev.valonso.tools.engine.proto.EngineEventPatchedApkSaveFailed as EngineEventPatchedApkSaveFailedProto
import dev.valonso.tools.engine.proto.EngineEventPatchedApkSaved as EngineEventPatchedApkSavedProto
import dev.valonso.tools.engine.proto.EngineEventRunCompleted as EngineEventRunCompletedProto
import dev.valonso.tools.engine.proto.EngineEventRunFailed as EngineEventRunFailedProto
import dev.valonso.tools.engine.proto.EngineEventScriptOutput as EngineEventScriptOutputProto
import dev.valonso.tools.engine.proto.EngineResult as EngineResultProto
import dev.valonso.tools.engine.proto.EngineResultBytecodeDiffResult as EngineResultBytecodeDiffResultProto
import dev.valonso.tools.engine.proto.EngineResultFingerprintMatches as EngineResultFingerprintMatchesProto
import dev.valonso.tools.engine.proto.EngineResultGenericResult as EngineResultGenericResultProto
import dev.valonso.tools.engine.proto.EngineResultItemError as EngineResultItemErrorProto
import dev.valonso.tools.engine.proto.EngineResultResourcePatchResult as EngineResultResourcePatchResultProto
import dev.valonso.tools.engine.proto.ExecutionResultResponse as ExecutionResultResponseProto
import dev.valonso.tools.engine.proto.InstructionCheckCast as InstructionCheckCastProto
import dev.valonso.tools.engine.proto.InstructionFeature as InstructionFeatureProto
import dev.valonso.tools.engine.proto.InstructionFieldAccess as InstructionFieldAccessProto
import dev.valonso.tools.engine.proto.InstructionInstanceOf as InstructionInstanceOfProto
import dev.valonso.tools.engine.proto.InstructionLiteral as InstructionLiteralProto
import dev.valonso.tools.engine.proto.InstructionMethodCall as InstructionMethodCallProto
import dev.valonso.tools.engine.proto.InstructionNewInstance as InstructionNewInstanceProto
import dev.valonso.tools.engine.proto.InstructionStringConst as InstructionStringConstProto
import dev.valonso.tools.engine.proto.MatchedMethodDto as MatchedMethodDtoProto
import dev.valonso.tools.engine.proto.MethodData as MethodDataProto
import dev.valonso.tools.engine.proto.MethodDataList as MethodDataListProto
import dev.valonso.tools.engine.proto.MethodDiffDto as MethodDiffDtoProto
import dev.valonso.tools.engine.proto.MethodFeaturesDto as MethodFeaturesDtoProto
import dev.valonso.tools.engine.proto.MethodInfoDto as MethodInfoDtoProto
import dev.valonso.tools.engine.proto.MethodSignatureDto as MethodSignatureDtoProto
import dev.valonso.tools.engine.proto.ResourceChangeDto as ResourceChangeDtoProto

/**
 * JNI-friendly facade over [EngineSession].
 *
 * Data crosses the JNI boundary as protobuf-encoded bytes.
 */
class JniFacade {
    private val scriptingHost = MorpheScriptingHost()
    private val session = EngineSession(scriptingHost)

    // -- APK lifecycle --------------------------------------------------------

    fun loadApkProto(path: String): ByteArray? {
        val identity = runBlocking { session.loadApk(File(path)) } ?: return null
        return ApkIdentityProto.ADAPTER.encode(identity.toProto())
    }

    fun unloadApk(apkId: String) {
        session.unloadApk(apkId)
    }

    fun getApkStatusProto(apkId: String): ByteArray? =
        runBlocking {
            session.withResolvedApk(apkId) { apk ->
                ApkStatusProto.ADAPTER.encode(
                    ApkStatusProto(
                        identity = apk.identity.toProto(),
                        class_count = apk.classes.size,
                        method_count = apk.methods.size,
                    ),
                )
            }
        }

    // -- Bulk method data export ----------------------------------------------

    fun getApkMethodDataProto(apkId: String): ByteArray? =
        runBlocking {
            session.withResolvedApk(apkId) { apk ->
                val javaTypeCache = HashMap<String, String>()
                val nestedJavaTypeCache = HashMap<String, String>()
                val accessFlagsCache = HashMap<Int, List<String>>()
                val items = ArrayList<MethodDataProto>(apk.methods.size)

                for (classDef in apk.classes) {
                    val classType = classDef.type
                    val className =
                        nestedJavaTypeCache.getOrPut(classType) {
                            dexToJavaNameWithNestedClasses(classType)
                        }
                    for (method in classDef.methods) {
                        items.add(
                            encodeMethodDataProto(
                                method = method,
                                definingClass = classType,
                                className = className,
                                javaTypeCache = javaTypeCache,
                                nestedJavaTypeCache = nestedJavaTypeCache,
                                accessFlagsCache = accessFlagsCache,
                            ),
                        )
                    }
                }

                MethodDataListProto.ADAPTER.encode(MethodDataListProto(items = items))
            }
        }

    // -- Method info ----------------------------------------------------------

    fun getMethodSmali(
        apkId: String,
        methodId: String,
    ): String? = session.getMethodSmali(apkId, methodId)

    // -- Script execution -----------------------------------------------------

    fun evaluateScriptProto(
        scriptPath: String,
        fingerprintResultCap: Int,
        savePatchedApks: Boolean,
    ): ByteArray =
        runBlocking {
            val config =
                EngineRunConfig(
                    fingerprintResultCap = fingerprintResultCap,
                    savePatchedApks = savePatchedApks,
                )
            val events = session.execute(scriptPath, config).mapNotNull { it.toProto() }
            ExecutionResultResponseProto.ADAPTER.encode(
                ExecutionResultResponseProto(events = events),
            )
        }

    // -- Lifecycle -------------------------------------------------------------

    fun close() {
        session.close()
    }
}

// -- Proto mapping extensions -------------------------------------------------

private fun encodeMethodDataProto(
    method: Method,
    definingClass: String,
    className: String,
    javaTypeCache: HashMap<String, String>,
    nestedJavaTypeCache: HashMap<String, String>,
    accessFlagsCache: HashMap<Int, List<String>>,
): MethodDataProto {
    val name = method.name
    val returnType = method.returnType
    val accessFlags = method.accessFlags
    val rawParams = method.parameterTypes
    val params =
        if (rawParams.isEmpty()) {
            emptyList()
        } else {
            ArrayList<String>(rawParams.size).apply {
                for (p in rawParams) add(p.toString())
            }
        }

    val shortId =
        buildString {
            append(name)
            append('(')
            for (p in params) append(p)
            append(')')
            append(returnType)
        }
    val uniqueId = "$definingClass->$shortId"
    val javaReturnType =
        javaTypeCache.getOrPut(returnType) {
            ReflectionUtils.dexToJavaName(returnType)
        }
    val javaParameterTypes =
        if (params.isEmpty()) {
            emptyList()
        } else {
            ArrayList<String>(params.size).apply {
                for (p in params) {
                    add(nestedJavaTypeCache.getOrPut(p) { dexToJavaNameWithNestedClasses(p) })
                }
            }
        }
    val javaAccessFlags =
        accessFlagsCache.getOrPut(accessFlags) {
            AccessFlags.getAccessFlagsForMethod(accessFlags).map { it.toString() }
        }
    val javaSignature =
        buildString {
            append(className)
            append('.')
            append(name)
            append('(')
            javaParameterTypes.joinTo(this, separator = ", ")
            append(')')
            append(javaReturnType)
        }

    val instructions = extractInstructionProtos(method, definingClass)

    return MethodDataProto(
        info =
            MethodInfoDtoProto(
                unique_id = uniqueId,
                defining_class = definingClass,
                name = name,
                return_type = returnType,
                parameters = params,
                access_flags = accessFlags,
                class_name = className,
                java_return_type = javaReturnType,
                java_parameter_types = javaParameterTypes,
                java_access_flags = javaAccessFlags,
                short_id = shortId,
                java_signature = javaSignature,
            ),
        features =
            MethodFeaturesDtoProto(
                signature =
                    MethodSignatureDtoProto(
                        return_type = returnType,
                        access_flags = accessFlags,
                        parameters = params,
                    ),
                instructions = instructions,
            ),
    )
}

private fun extractInstructionProtos(
    method: Method,
    definingClass: String,
): List<InstructionFeatureProto> {
    val rawInstructions = method.instructionsOrNull ?: return emptyList()
    return buildList {
        rawInstructions.forEachIndexed { index, instruction ->
            when {
                instruction is WideLiteralInstruction -> {
                    add(
                        InstructionFeatureProto(
                            index = index,
                            literal = InstructionLiteralProto(value_ = instruction.wideLiteral),
                        ),
                    )
                }

                instruction is ReferenceInstruction -> {
                    when (instruction.referenceType) {
                        ReferenceType.STRING -> {
                            val opcode = instruction.opcode
                            if (opcode == Opcode.CONST_STRING || opcode == Opcode.CONST_STRING_JUMBO) {
                                val ref = instruction.reference as? StringReference
                                if (ref != null) {
                                    add(
                                        InstructionFeatureProto(
                                            index = index,
                                            string_const = InstructionStringConstProto(patch_tools_string = ref.string),
                                        ),
                                    )
                                }
                            }
                        }

                        ReferenceType.METHOD -> {
                            val ref = instruction.reference as? MethodReference
                            if (ref != null) {
                                val refClass = ref.definingClass
                                val refParams = ref.parameterTypes
                                val paramList =
                                    if (refParams.isEmpty()) {
                                        emptyList()
                                    } else {
                                        ArrayList<String>(refParams.size).apply {
                                            for (p in refParams) add(p.toString())
                                        }
                                    }
                                add(
                                    InstructionFeatureProto(
                                        index = index,
                                        method_call =
                                            InstructionMethodCallProto(
                                                defining_class = refClass,
                                                same_defining_class = refClass == definingClass,
                                                use_this_defining_class = false,
                                                name = ref.name,
                                                parameters = paramList,
                                                return_type = ref.returnType,
                                            ),
                                    ),
                                )
                            }
                        }

                        ReferenceType.FIELD -> {
                            val ref = instruction.reference as? FieldReference
                            if (ref != null) {
                                val refClass = ref.definingClass
                                add(
                                    InstructionFeatureProto(
                                        index = index,
                                        field_access =
                                            InstructionFieldAccessProto(
                                                defining_class = refClass,
                                                same_defining_class = refClass == definingClass,
                                                use_this_defining_class = false,
                                                name = ref.name,
                                                field_type = ref.type,
                                            ),
                                    ),
                                )
                            }
                        }

                        ReferenceType.TYPE -> {
                            when (instruction.opcode) {
                                Opcode.NEW_INSTANCE,
                                Opcode.NEW_ARRAY,
                                -> {
                                    val ref = instruction.reference as? TypeReference
                                    if (ref != null) {
                                        add(
                                            InstructionFeatureProto(
                                                index = index,
                                                new_instance = InstructionNewInstanceProto(instance_type = ref.type),
                                            ),
                                        )
                                    }
                                }

                                Opcode.INSTANCE_OF -> {
                                    val ref = instruction.reference as? TypeReference
                                    if (ref != null) {
                                        add(
                                            InstructionFeatureProto(
                                                index = index,
                                                instance_of = InstructionInstanceOfProto(instance_type = ref.type),
                                            ),
                                        )
                                    }
                                }

                                Opcode.CHECK_CAST -> {
                                    val ref = instruction.reference as? TypeReference
                                    if (ref != null) {
                                        add(
                                            InstructionFeatureProto(
                                                index = index,
                                                check_cast = InstructionCheckCastProto(cast_type = ref.type),
                                            ),
                                        )
                                    }
                                }

                                else -> {}
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun ApkIdentity.toProto(): ApkIdentityProto =
    ApkIdentityProto(
        id = id,
        source_file_path = sourceFilePath,
        package_name = packageName,
        package_version = packageVersion,
    )

private fun EngineEvent.toProto(): EngineEventProto? =
    when (this) {
        is EngineEvent.ItemResult -> {
            EngineEventProto(
                item_result =
                    EngineEventItemResultProto(
                        item_id = itemId.label,
                        apk_id = apk.friendlyName,
                        result = result.toProto(),
                    ),
            )
        }

        is EngineEvent.RunCompleted -> {
            EngineEventProto(
                run_completed =
                    EngineEventRunCompletedProto(
                        total_items = totalItems,
                        total_apks = totalApks,
                        errors = errors,
                    ),
            )
        }

        is EngineEvent.RunFailed -> {
            EngineEventProto(
                run_failed = EngineEventRunFailedProto(error = error),
            )
        }

        is EngineEvent.ScriptOutput -> {
            EngineEventProto(
                script_output =
                    EngineEventScriptOutputProto(
                        text = text,
                        item_id = itemId?.label,
                        apk_id = apk?.id,
                        apk_label = apk?.friendlyName,
                    ),
            )
        }

        is EngineEvent.PatchedApkSaved -> {
            EngineEventProto(
                patched_apk_saved =
                    EngineEventPatchedApkSavedProto(
                        apk_path = apkPath,
                        apk_id = apk.id,
                        item_id = itemId.label,
                        apk_label = apk.friendlyName,
                    ),
            )
        }

        is EngineEvent.PatchedApkSaveFailed -> {
            EngineEventProto(
                patched_apk_save_failed =
                    EngineEventPatchedApkSaveFailedProto(
                        apk_id = apk.id,
                        item_id = itemId?.label,
                        error = error,
                        apk_label = apk.friendlyName,
                    ),
            )
        }

        else -> {
            null
        }
    }

private fun EngineResult.toProto(): EngineResultProto =
    when (this) {
        is EngineResult.FingerprintMatches -> {
            EngineResultProto(
                fingerprint_matches =
                    EngineResultFingerprintMatchesProto(
                        methods = methods.map { it.toProto() },
                        total_matches = totalMatches,
                    ),
            )
        }

        is EngineResult.BytecodePatchResult -> {
            EngineResultProto(
                bytecode_diff_result =
                    EngineResultBytecodeDiffResultProto(
                        method_diffs = methodDiffs.map { it.toProto() },
                        class_diffs = classDiffs.map { it.toProto() },
                    ),
            )
        }

        is EngineResult.ResourcePatchResult -> {
            EngineResultProto(
                resource_patch_result =
                    EngineResultResourcePatchResultProto(
                        resource_changes = resourceChanges.map { it.toProto() },
                    ),
            )
        }

        is EngineResult.GenericResult -> {
            EngineResultProto(
                generic_result =
                    EngineResultGenericResultProto(
                        type_name = typeName,
                        text_representation = textRepresentation,
                    ),
            )
        }

        is EngineResult.ItemError -> {
            EngineResultProto(
                item_error = EngineResultItemErrorProto(message = message),
            )
        }
    }

private fun MatchedMethod.toProto(): MatchedMethodDtoProto =
    MatchedMethodDtoProto(
        unique_id = uniqueId,
        defining_class = definingClass,
        method_name = methodName,
        return_type = returnType,
        parameters = parameters,
    )

private fun MethodDiff.toProto(): MethodDiffDtoProto =
    MethodDiffDtoProto(
        method_id = methodId,
        original_smali = originalSmali,
        modified_smali = modifiedSmali,
        change_kind = changeKind.toProto(),
    )

private fun ClassDiff.toProto(): ClassDiffDtoProto =
    ClassDiffDtoProto(
        class_type = classType,
        change_kind = changeKind.toProto(),
        original_header = originalHeader,
        modified_header = modifiedHeader,
    )

private fun ResourceChange.toProto(): ResourceChangeDtoProto =
    ResourceChangeDtoProto(
        relative_path = relativePath,
        kind = kind.toProto(),
        original_content = originalContent,
        modified_content = modifiedContent,
        original_hash = originalHash,
        modified_hash = modifiedHash,
    )

private fun MethodChangeKind.toProto(): MethodDiffDtoProto.ChangeKind =
    when (this) {
        MethodChangeKind.Modified -> MethodDiffDtoProto.ChangeKind.MODIFIED
        MethodChangeKind.Added -> MethodDiffDtoProto.ChangeKind.ADDED
        MethodChangeKind.Deleted -> MethodDiffDtoProto.ChangeKind.DELETED
    }

private fun ClassChangeKind.toProto(): ClassDiffDtoProto.ChangeKind =
    when (this) {
        ClassChangeKind.Added -> ClassDiffDtoProto.ChangeKind.ADDED
        ClassChangeKind.Modified -> ClassDiffDtoProto.ChangeKind.MODIFIED
    }

private fun ResourceChangeKind.toProto(): ResourceChangeDtoProto.Kind =
    when (this) {
        ResourceChangeKind.Added -> ResourceChangeDtoProto.Kind.ADDED
        ResourceChangeKind.Modified -> ResourceChangeDtoProto.Kind.MODIFIED
        ResourceChangeKind.Deleted -> ResourceChangeDtoProto.Kind.DELETED
    }
