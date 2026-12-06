package dev.valonso.tools.engine.apk

import app.morphe.patcher.Fingerprint
import app.morphe.patcher.Patcher
import app.morphe.patcher.PatcherConfig
import app.morphe.patcher.apk.ApkManifest
import app.morphe.patcher.currentPatcherVersion
import app.morphe.patcher.dex.DexReadWrite
import app.morphe.patcher.patch.Patch
import app.morphe.patcher.patch.decode
import app.morphe.patcher.patch.patch
import app.morphe.patcher.patch.resourceFile
import app.morphe.patcher.util.proxy.mutableTypes.MutableClass
import app.morphe.patcher.util.proxy.mutableTypes.MutableMethod
import com.android.tools.smali.dexlib2.dexbacked.DexBackedMethod
import com.android.tools.smali.dexlib2.iface.ClassDef
import com.android.tools.smali.dexlib2.iface.Method
import com.android.tools.smali.dexlib2.iface.MethodParameter
import dev.valonso.tools.engine.ApkIdentity
import dev.valonso.tools.engine.ClassChangeKind
import dev.valonso.tools.engine.ClassDiff
import dev.valonso.tools.engine.MethodChangeKind
import dev.valonso.tools.engine.MethodDiff
import dev.valonso.tools.engine.PatchDiffResult
import dev.valonso.tools.engine.ResourceChange
import dev.valonso.tools.engine.ResourceChangeKind
import dev.valonso.tools.engine.method.dexToJavaNameWithNestedClasses
import dev.valonso.tools.engine.method.javaReturnType
import dev.valonso.tools.engine.method.uniqueId
import dev.valonso.tools.engine.patcher.ResourceChangeSet
import dev.valonso.tools.engine.patcher.ResourcePath
import dev.valonso.tools.engine.patcher.resourceChanges
import dev.valonso.tools.engine.patcher.resourceCoder
import dev.valonso.tools.engine.smali.toClassDefinition
import dev.valonso.tools.engine.smali.toHeaderSmaliString
import dev.valonso.tools.engine.smali.toSmaliString
import io.github.oshai.kotlinlogging.KotlinLogging
import kotlinx.coroutines.flow.collect
import java.io.File
import java.security.MessageDigest
import java.util.HexFormat
import java.util.UUID

class LoadedApk(
    val sourceFile: File,
    val workingFile: File,
    private val temporaryInputPath: File?,
    private val obbFiles: Map<String, File>,
    patcherTemporaryFilesPath: File,
    val contentHash: String,
) {
    companion object {
        private val logger = KotlinLogging.logger("LoadedApk")
        private val hexFormat = HexFormat.of()
        private const val HASH_BUFFER_SIZE = 64 * 1024

        fun computeContentHash(sourceFile: File): String =
            MessageDigest
                .getInstance("SHA-256")
                .let { digest ->
                    sourceFile.inputStream().use { input ->
                        val buffer = ByteArray(HASH_BUFFER_SIZE)
                        while (true) {
                            val bytesRead = input.read(buffer)
                            if (bytesRead < 0) break
                            if (bytesRead > 0) {
                                digest.update(buffer, 0, bytesRead)
                            }
                        }
                    }
                    hexFormat.formatHex(digest.digest())
                }

        private fun computeContentHash(bytes: ByteArray): String = hexFormat.formatHex(MessageDigest.getInstance("SHA-256").digest(bytes))

        fun load(
            sourceFile: File,
            patcherTemporaryFilesPath: File,
            contentHash: String = computeContentHash(sourceFile),
        ): LoadedApk {
            val preparedInput = ApkInputSupport.prepare(sourceFile, patcherTemporaryFilesPath)
            return try {
                LoadedApk(
                    sourceFile = preparedInput.sourceFile,
                    workingFile = preparedInput.workingFile,
                    temporaryInputPath = preparedInput.temporaryInputPath,
                    obbFiles = preparedInput.obbFiles,
                    patcherTemporaryFilesPath = patcherTemporaryFilesPath,
                    contentHash = contentHash,
                )
            } catch (exception: Exception) {
                preparedInput.temporaryInputPath?.deleteRecursively()
                throw exception
            }
        }
    }

    val packageName: String
    val versionName: String
    private val patcherTempPath: File
    private val classList: List<ClassDef>
    val classes: List<ClassDef>
        get() = classList

    private val methodList: List<Method>
    val methods: List<Method>
        get() = methodList

    private val classesByType: Map<String, ClassDef>
    private val methodsById: Map<String, Method>
    private val methodsByJavaSignature: Map<String, Method> by lazy {
        buildMethodJavaSignatureIndex(classList)
    }

    val friendlyName: String
        get() = "$packageName / $versionName"

    private val _id: String by lazy {
        computeContentHash(this.sourceFile.absolutePath.toByteArray())
    }
    val id: String
        get() = _id

    val identity: ApkIdentity
        get() =
            ApkIdentity(
                id = id,
                sourceFilePath = sourceFile.absolutePath,
                packageName = packageName,
                packageVersion = versionName,
            )

    init {
        logger.info { "Initializing LoadedApk from ${this.sourceFile.absolutePath}" }
        if (this.workingFile != this.sourceFile) {
            logger.info { "Using merged working APK at ${this.workingFile.absolutePath}" }
        }
        this.patcherTempPath = File(patcherTemporaryFilesPath, UUID.randomUUID().toString())
        logger.debug { "Patcher temporary files path: ${this.patcherTempPath.absolutePath}" }

        val manifest = ApkManifest.of(this.workingFile)
        packageName = manifest.packageName
        versionName = manifest.versionName.orEmpty()
        logger.info { "Package metadata: $packageName/$versionName" }

        classList =
            DexReadWrite
                .readMultidexFileFromZip(
                    this.workingFile,
                    this.patcherTempPath.resolve("engine-dex-load"),
                    inMemory = true,
                ).dexFile
                .classes
                .toList()
        methodList = classList.flatMap { dexClass -> dexClass.methods }
        classesByType = classList.associateBy { it.type }
        methodsById = methodList.associateBy { it.uniqueId }
        logger.info { "Loaded ${classList.size} classes and ${methodList.size} methods" }
    }

    fun getMethodById(methodId: String): Method? {
        logger.debug { "Searching for method by ID: $methodId" }
        return methodsById[methodId]
    }

    fun getMethodByJavaSignature(javaSignature: String): Method? {
        logger.debug { "Searching for method by Java signature: $javaSignature" }
        return methodsByJavaSignature[javaSignature]
    }

    fun getMethodSmaliString(method: Method): String? {
        val classDef = classesByType[method.definingClass] ?: return null
        return method.toSmaliString(classDef)
    }

    fun getMethodSmaliStringById(methodId: String): String? {
        logger.debug { "Searching for method string by ID: $methodId" }
        val method = getMethodById(methodId) ?: return null
        return getMethodSmaliString(method)
    }

    /**
     * Runs [patches] in one patcher session and collects their bytecode and resource changes.
     *
     * Neither comparison depends on patch names, which decide the execution order: the bytecode is
     * compared once every patch has executed and finalized, and the changed resources are the ones
     * Morphe tracks for encoding the patched APK, compared with the same resources decoded from the
     * unpatched APK.
     */
    suspend fun runPatchesAndCollectDiffs(patches: List<Patch>): PatchDiffResult {
        logger.debug { "Running ${patches.size} patch(es) for ${sourceFile.name} and collecting diffs" }

        val methodDiffs = mutableMapOf<String, MethodDiff>()
        val classDiffs = mutableListOf<ClassDiff>()
        lateinit var patchedResources: Map<ResourcePath, ResourceContent>

        val resourceChangeSet =
            createPatcher().use { patcher ->
                patcher += patches.toSet()
                patcher().collect { result ->
                    result.exception?.let { exception ->
                        logger.warn(exception) { "Exception during unified patch execution" }
                        throwPatchExecutionFailure(
                            phase = "patch execution",
                            patchName = result.patch.name,
                            exception = exception,
                        )
                    }
                }

                collectBytecodeChanges(patcher, methodDiffs, classDiffs)
                patcher.resourceChanges(packageName).also { changes ->
                    patchedResources = changes.modified.mapValues { (path, file) -> ResourceContent.read(path, file) }
                }
            }

        val resourceChanges =
            buildResourceChanges(
                changes = resourceChangeSet,
                patched = patchedResources,
                original = readOriginalResources(resourceChangeSet.paths),
            )

        logger.debug {
            "Finished patch diff. ${methodDiffs.size} method changes, ${classDiffs.size} class changes, " +
                "${resourceChanges.size} resource changes."
        }
        return PatchDiffResult(methodDiffs.values.toList(), classDiffs, resourceChanges)
    }

    /**
     * Decodes [paths] from the unpatched APK with a patcher of its own, which decodes only what is
     * requested, and reads them. Resources the APK does not have are left out.
     */
    private suspend fun readOriginalResources(paths: Set<ResourcePath>): Map<ResourcePath, ResourceContent> {
        if (paths.isEmpty()) return emptyMap()

        val originals = mutableMapOf<ResourcePath, ResourceContent>()
        createPatcher().use { patcher ->
            val readPatch =
                patch("Read original resources for diff collection") {
                    execute {
                        paths.forEach { path ->
                            val file =
                                if (path.packageName == null) {
                                    resourceFile(path.path)
                                } else {
                                    decode(path.path, packageName = path.packageName).firstOrNull()?.let { decoded ->
                                        patcher.resourceCoder.packageDirectories[path.packageName]?.resolve(decoded)
                                    }
                                }
                            file?.takeIf(File::isFile)?.let { originals[path] = ResourceContent.read(path, it) }
                        }
                    }
                }

            patcher += setOf(readPatch)
            patcher().collect { result ->
                result.exception?.let { exception ->
                    throw IllegalStateException("Failed to read the original resources: ${exception.message}", exception)
                }
            }
        }
        return originals
    }

    suspend fun searchFingerprint(fingerprint: Fingerprint): List<Method> {
        logger.debug { "Searching for all methods matching fingerprint: $fingerprint" }
        val matches = mutableListOf<Method>()
        val foundMethodIds = mutableSetOf<String>()

        try {
            val searchPatch =
                patch("Temporary patch for exhaustive fingerprint search") {
                    execute {
                        fingerprint.matchAllOrNull()?.forEach { match ->
                            if (foundMethodIds.add(match.method.uniqueId)) {
                                matches += match.method
                            }
                        }
                    }
                }

            createPatcher().use { patcher ->
                patcher += setOf(searchPatch)
                patcher().collect { result ->
                    result.exception?.let {
                        logger.warn(it) { "Exception during single-pass fingerprint search" }
                    }
                }
            }
        } finally {
            fingerprint.clearMatch()
        }

        logger.debug {
            "Finished searching fingerprint $fingerprint. Found ${foundMethodIds.size} unique methods."
        }
        return matches
    }

    /**
     * Creates a patcher for this APK. Every patcher session starts from the unpatched APK, and the
     * caller closes the patcher once done with it.
     */
    fun createPatcher(temporaryFilesPath: File = patcherTempPath): Patcher =
        Patcher(
            PatcherConfig(
                apkFile = workingFile,
                temporaryFilesPath = temporaryFilesPath,
                // Scripts are written against this Morphe version, so they get its behavior, such as
                // decoding only the resources patches request, as a patch bundle built for it would.
                targetPatcherVersion = currentPatcherVersion,
                obbFiles = obbFiles,
            ),
        )

    fun dispose() {
        runCatching { patcherTempPath.deleteRecursively() }
            .onFailure { logger.warn(it) { "Failed to delete patcher temp path ${patcherTempPath.absolutePath}" } }
        temporaryInputPath?.let { tempInputPath ->
            runCatching { tempInputPath.deleteRecursively() }
                .onFailure {
                    logger.warn(it) {
                        "Failed to delete temporary input path ${tempInputPath.absolutePath}"
                    }
                }
        }
    }

    private fun throwPatchExecutionFailure(
        phase: String,
        patchName: String?,
        exception: Throwable,
    ): Nothing {
        val resolvedPatchName = patchName?.takeIf(String::isNotBlank) ?: "patch"
        val reason = exception.message ?: exception::class.qualifiedName ?: "Unknown error"
        throw IllegalStateException(
            "Patch \"$resolvedPatchName\" failed during $phase: $reason",
            exception,
        )
    }

    /**
     * Compares the classes of a patcher whose patches have all executed and finalized against the
     * original classes, detecting:
     * - Modified methods (smali changed)
     * - Added methods (present in mutated class but not original)
     * - Deleted methods (present in original but not mutated class)
     * - New extension classes (no original counterpart)
     * - Class-level structural changes (fields, interfaces, superclass, access flags)
     */
    private fun collectBytecodeChanges(
        patcher: Patcher,
        methodDiffs: MutableMap<String, MethodDiff>,
        classDiffs: MutableList<ClassDiff>,
    ) {
        val bytecode = patcher.context.bytecodeContext
        // Still pending means no patch used the bytecode, so there is nothing to compare.
        if (bytecode.decodeOnFirstUse) return

        bytecode.patchClasses.forEach { classDef ->
            if (classDef !is MutableClass) return@forEach

            val originalClass = classesByType[classDef.type]

            if (originalClass != null) {
                if (classDef.areMethodsCreated) {
                    // Existing class whose methods were accessed — compare methods bidirectionally
                    val originalMethodsById = originalClass.methods.associateBy { it.uniqueId }
                    val mutatedMethodsById = classDef.methods.associateBy { it.uniqueId }
                    val originalClassDef by lazy { originalClass.toClassDefinition() }
                    val mutatedClassDef by lazy { classDef.toClassDefinition() }

                    // Check mutated methods: modified or added
                    for ((methodId, mutatedMethod) in mutatedMethodsById) {
                        val originalMethod = originalMethodsById[methodId]
                        if (originalMethod != null) {
                            if (isUnchangedMutableMethod(mutatedMethod, originalMethod)) {
                                continue
                            }
                            val originalSmali = originalMethod.toSmaliString(originalClassDef)
                            val modifiedSmali = mutatedMethod.forWriting().toSmaliString(mutatedClassDef)
                            if (originalSmali != null && modifiedSmali != null && originalSmali != modifiedSmali) {
                                methodDiffs[methodId] =
                                    MethodDiff(
                                        methodId = methodId,
                                        originalSmali = originalSmali,
                                        modifiedSmali = modifiedSmali,
                                        changeKind = MethodChangeKind.Modified,
                                    )
                            }
                        } else {
                            // Method exists in mutated class but not original → Added
                            val modifiedSmali = mutatedMethod.forWriting().toSmaliString(mutatedClassDef)
                            if (modifiedSmali != null) {
                                methodDiffs[methodId] =
                                    MethodDiff(
                                        methodId = methodId,
                                        originalSmali = "",
                                        modifiedSmali = modifiedSmali,
                                        changeKind = MethodChangeKind.Added,
                                    )
                            }
                        }
                    }

                    // Check for deleted methods: present in original but missing in mutated class
                    for ((methodId, originalMethod) in originalMethodsById) {
                        if (methodId !in mutatedMethodsById) {
                            val originalSmali = originalMethod.toSmaliString(originalClassDef)
                            if (originalSmali != null) {
                                methodDiffs[methodId] =
                                    MethodDiff(
                                        methodId = methodId,
                                        originalSmali = originalSmali,
                                        modifiedSmali = "",
                                        changeKind = MethodChangeKind.Deleted,
                                    )
                            }
                        }
                    }
                }

                // Check class-level structural changes (fields, interfaces, superclass, annotations, access flags)
                val originalHeader = originalClass.toHeaderSmaliString()
                val modifiedHeader = classDef.toHeaderSmaliString()
                if (originalHeader != modifiedHeader) {
                    classDiffs.add(
                        ClassDiff(
                            classType = classDef.type,
                            changeKind = ClassChangeKind.Modified,
                            originalHeader = originalHeader,
                            modifiedHeader = modifiedHeader,
                        ),
                    )
                }
            } else {
                // New class (extension or integration) — all methods are new
                val mutatedClassDef = classDef.toClassDefinition()
                for (mutatedMethod in classDef.methods) {
                    val modifiedSmali = mutatedMethod.forWriting().toSmaliString(mutatedClassDef)
                    if (modifiedSmali != null) {
                        val methodId = mutatedMethod.uniqueId
                        methodDiffs[methodId] =
                            MethodDiff(
                                methodId = methodId,
                                originalSmali = "",
                                modifiedSmali = modifiedSmali,
                                changeKind = MethodChangeKind.Added,
                            )
                    }
                }
                classDiffs.add(
                    ClassDiff(
                        classType = classDef.type,
                        changeKind = ClassChangeKind.Added,
                        originalHeader = "",
                        modifiedHeader = classDef.toHeaderSmaliString(),
                    ),
                )
            }
        }
    }

    private fun buildResourceChanges(
        changes: ResourceChangeSet,
        patched: Map<ResourcePath, ResourceContent>,
        original: Map<ResourcePath, ResourceContent>,
    ): List<ResourceChange> =
        changes.paths.sortedBy { it.displayPath }.mapNotNull { path ->
            val originalContent = original[path]
            val patchedContent = patched[path]
            val kind =
                when {
                    patchedContent == null -> ResourceChangeKind.Deleted.takeIf { originalContent != null }
                    originalContent == null -> ResourceChangeKind.Added
                    originalContent.hash == patchedContent.hash -> null
                    else -> ResourceChangeKind.Modified
                } ?: return@mapNotNull null

            if (path.isXml) {
                ResourceChange(
                    relativePath = path.displayPath,
                    kind = kind,
                    originalContent = originalContent?.text,
                    modifiedContent = patchedContent?.text,
                )
            } else {
                ResourceChange(
                    relativePath = path.displayPath,
                    kind = kind,
                    originalHash = originalContent?.hash,
                    modifiedHash = patchedContent?.hash,
                )
            }
        }

    /** A resource read from a working directory, which the patcher deletes once it is closed. */
    private class ResourceContent(
        val text: String?,
        val hash: String,
    ) {
        companion object {
            fun read(
                path: ResourcePath,
                file: File,
            ): ResourceContent =
                if (path.isXml) {
                    val bytes = file.readBytes()
                    ResourceContent(
                        text = bytes.toString(Charsets.UTF_8),
                        hash = computeContentHash(bytes),
                    )
                } else {
                    ResourceContent(
                        text = null,
                        hash = computeContentHash(file),
                    )
                }
        }
    }
}

private fun isUnchangedMutableMethod(
    mutated: MutableMethod,
    original: Method,
): Boolean {
    if (mutated.isImplementationCreated) return false
    val source = mutated.sourceMethod as? DexBackedMethod ?: return false
    if (source.definingClass != original.definingClass ||
        source.name != original.name ||
        source.returnType != original.returnType ||
        source.parameterTypes != original.parameterTypes
    ) {
        return false
    }
    if (mutated.accessFlags != original.accessFlags) return false
    if (mutated.annotations != original.annotations) return false
    if (mutated.hiddenApiRestrictions != original.hiddenApiRestrictions) return false
    return hasSameParameterMetadata(mutated.parameters, original.parameters)
}

private fun hasSameParameterMetadata(
    a: List<MethodParameter>,
    b: List<MethodParameter>,
): Boolean {
    if (a.size != b.size) return false
    for (i in a.indices) {
        val pa = a[i]
        val pb = b[i]
        if (pa.type != pb.type || pa.name != pb.name || pa.annotations != pb.annotations) {
            return false
        }
    }
    return true
}

private fun buildMethodJavaSignatureIndex(classes: List<ClassDef>): Map<String, Method> =
    buildMap {
        val nestedTypeCache = HashMap<String, String>()
        for (classDef in classes) {
            val className =
                nestedTypeCache.getOrPut(classDef.type) {
                    dexToJavaNameWithNestedClasses(classDef.type)
                }
            for (method in classDef.methods) {
                val signature =
                    buildString {
                        append(className)
                        append('.')
                        append(method.name)
                        append('(')
                        var first = true
                        for (param in method.parameterTypes) {
                            if (!first) append(", ")
                            first = false
                            val paramStr = param.toString()
                            append(nestedTypeCache.getOrPut(paramStr) { dexToJavaNameWithNestedClasses(paramStr) })
                        }
                        append(')')
                        append(method.javaReturnType)
                    }
                if (signature !in this) {
                    put(signature, method)
                }
            }
        }
    }
