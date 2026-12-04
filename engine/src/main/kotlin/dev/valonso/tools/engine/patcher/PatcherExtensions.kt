package dev.valonso.tools.engine.patcher

import app.morphe.patcher.Patcher
import app.morphe.patcher.patch.ResourcePatchContext
import app.morphe.patcher.resource.ResourceMode
import app.morphe.patcher.resource.coder.ResourceCoder

// The patcher exposes the deleted files only through PatcherResult, which compiles the whole APK.
private val resourceCoderField =
    ResourcePatchContext::class.java.getDeclaredField("resourceCoder").apply {
        isAccessible = true
    }

fun Patcher.deletedResourcePaths(): Set<String> {
    val resourceCoder = resourceCoderField.get(context.resourceContext) as ResourceCoder
    // The mode only matters when native libraries are stripped to some architectures, which the engine never does.
    return resourceCoder.getDeletedFiles(ResourceMode.FULL)
}
