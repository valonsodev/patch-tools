package dev.valonso.tools.engine.patcher

import app.morphe.patcher.Patcher
import app.morphe.patcher.patch.ResourcePatchContext
import app.morphe.patcher.resource.ResourceMode
import app.morphe.patcher.resource.coder.ArsclibResourceCoder
import java.io.File

/**
 * A resource of the APK by the path Morphe decodes it to and patches use, such as
 * `res/values/strings.xml`. That is its name in the archive unless the APK was built with
 * shortened resource names, such as `res/SD.png` for `res/mipmap-hdpi/ic_launcher.png`.
 *
 * @param packageName The resource package a `res/` path belongs to, or null for the main package and
 *   for entries outside `res/`, which [app.morphe.patcher.patch.resourceFile] resolves on its own.
 */
internal data class ResourcePath(
    val packageName: String?,
    val path: String,
) {
    val displayPath: String
        get() = packageName?.let { "$it/$path" } ?: path

    val isXml: Boolean
        get() = path.lowercase().endsWith(".xml")
}

/**
 * The resources a patcher session changed, as Morphe tracks them for encoding the patched APK.
 *
 * @param modified Changed or added resources, with the file that holds their patched content.
 * @param deleted Resources the patches deleted.
 */
internal class ResourceChangeSet(
    val modified: Map<ResourcePath, File>,
    val deleted: Set<ResourcePath>,
) {
    val paths: Set<ResourcePath>
        get() = modified.keys + deleted
}

private val resourceCoderField =
    ResourcePatchContext::class.java.getDeclaredField("resourceCoder").apply {
        isAccessible = true
    }

/** The coder Morphe decodes, tracks and encodes the resources of this patcher with. */
internal val Patcher.resourceCoder: ArsclibResourceCoder
    get() = resourceCoderField.get(context.resourceContext) as ArsclibResourceCoder

/**
 * Collects what the patches of this patcher changed in the resources, after they all executed.
 *
 * Uses Morphe's own change tracking, the same steps it takes before encoding the resources: documents
 * patches edited in their binary form are written out as text, and the working directory is compared
 * against what was decoded.
 *
 * @param mainPackageName The package name of the APK, whose resources need no package to be resolved.
 */
internal fun Patcher.resourceChanges(mainPackageName: String): ResourceChangeSet {
    val coder = resourceCoder
    // Nothing was decoded or extracted, so no patch used the resources.
    if (context.resourceContext.decodeOnFirstUse && coder.packageDirectories.isEmpty()) {
        return ResourceChangeSet(emptyMap(), emptySet())
    }

    coder.xmlStore.writeOutAll()
    coder.detectFileChanges()

    // Morphe names deleted files by their archive name, and the files on disk by the decoded path.
    fun decodedPath(archiveName: String) = coder.pathMap.getAlias(archiveName) ?: archiveName

    fun resourcePathOf(file: File): ResourcePath? =
        coder.packageDirectories.firstNotNullOfOrNull { (packageName, directory) ->
            file.relativeToOrNull(directory)?.let { relative ->
                ResourcePath(
                    packageName.takeUnless { it == mainPackageName },
                    relative.invariantSeparatorsPath,
                )
            }
        }

    fun rootPathOf(file: File): ResourcePath? =
        file.relativeToOrNull(coder.otherResourcesRootDirectory)?.let { relative ->
            ResourcePath(null, relative.invariantSeparatorsPath)
        }

    val modified =
        buildMap {
            coder.modifiedResResources.forEach { file -> resourcePathOf(file)?.let { put(it, file) } }
            coder.modifiedBinaryResources.forEach { file -> rootPathOf(file)?.let { put(it, file) } }
            // The manifest is not tracked like other files. It is on disk once a patch read or changed it,
            // and whether it changed is settled by comparing it with the original.
            coder.workingDir
                .resolve(MANIFEST_PATH)
                .takeIf(File::isFile)
                ?.let { put(ResourcePath(null, MANIFEST_PATH), it) }
        }

    val deleted =
        buildSet {
            coder.deletedResourceFiles.forEach { add(ResourcePath(null, decodedPath(it))) }
            coder.deletedValuesFiles.forEach { file -> resourcePathOf(file)?.let(::add) }
            // The mode only matters when native libraries are stripped to some architectures, which the engine never does.
            coder.getDeletedFiles(ResourceMode.FULL).forEach { add(ResourcePath(null, decodedPath(it))) }
        } - modified.keys

    return ResourceChangeSet(modified, deleted)
}

private const val MANIFEST_PATH = "AndroidManifest.xml"
