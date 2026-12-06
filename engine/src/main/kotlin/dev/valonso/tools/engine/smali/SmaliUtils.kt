package dev.valonso.tools.engine.smali

import com.android.tools.smali.baksmali.Adaptors.ClassDefinition
import com.android.tools.smali.baksmali.Adaptors.Format.InstructionMethodItemFactory
import com.android.tools.smali.baksmali.Adaptors.MethodDefinition
import com.android.tools.smali.baksmali.Adaptors.MethodItem
import com.android.tools.smali.baksmali.Adaptors.RegisterFormatter
import com.android.tools.smali.baksmali.BaksmaliOptions
import com.android.tools.smali.baksmali.formatter.BaksmaliWriter
import com.android.tools.smali.dexlib2.iface.ClassDef
import com.android.tools.smali.dexlib2.iface.Method
import com.android.tools.smali.dexlib2.iface.instruction.Instruction
import com.android.tools.smali.dexlib2.util.MethodUtil
import java.io.StringWriter

fun ClassDef.toClassDefinition(): ClassDefinition = ClassDefinition(BaksmaliOptions(), this)

fun ClassDef.toSmaliString(): String {
    val stringWriter = StringWriter()
    val baksmaliWriter = BaksmaliWriter(stringWriter, null)
    this.toClassDefinition().writeTo(baksmaliWriter)
    return stringWriter.toString()
}

/**
 * Renders just the class header (directives, interfaces, annotations, fields)
 * without methods. Useful for detecting class-level structural changes.
 *
 * Exposes `directMethods` during [ClassDefinition] construction so baksmali's
 * `<clinit>` static-field detection matches full class output, then hides all
 * methods during [ClassDefinition.writeTo] so no method bodies are disassembled.
 */
fun ClassDef.toHeaderSmaliString(): String {
    val headerOnly = HeaderOnlyClassDef(this)
    val classDefinition = ClassDefinition(BaksmaliOptions(), headerOnly)
    headerOnly.finishConstructor()
    val stringWriter = StringWriter()
    val baksmaliWriter = BaksmaliWriter(stringWriter, null)
    classDefinition.writeTo(baksmaliWriter)
    return stringWriter.toString().trimEnd()
}

private class HeaderOnlyClassDef(
    private val delegate: ClassDef,
) : ClassDef by delegate {
    private var inConstructor = true

    fun finishConstructor() {
        inConstructor = false
    }

    override fun getDirectMethods(): Iterable<Method> = if (inConstructor) delegate.directMethods else emptyList()

    override fun getVirtualMethods(): Iterable<Method> = emptyList()

    override fun getMethods(): Iterable<Method> = emptyList()
}

fun Method.toMethodDefinition(classDef: ClassDef): MethodDefinition? = toMethodDefinition(classDef.toClassDefinition())

fun Method.toMethodDefinition(classDefinition: ClassDefinition): MethodDefinition? {
    // Return null if the method has no implementation (abstract, interface, or native methods)
    val impl = implementation ?: return null
    val methodDefinition = MethodDefinition(classDefinition, this, impl)
    methodDefinition.registerFormatter =
        RegisterFormatter(
            methodDefinition.classDef.options,
            methodDefinition.methodImpl.registerCount,
            MethodUtil.getParameterRegisterCount(this),
        )
    return methodDefinition
}

fun Method.toSmaliString(classDef: ClassDef): String? = toSmaliString(classDef.toClassDefinition())

fun Method.toSmaliString(classDefinition: ClassDefinition): String? {
    val methodDefinition = this.toMethodDefinition(classDefinition) ?: return null
    val stringWriter = StringWriter()
    val baksmaliWriter = BaksmaliWriter(stringWriter, null)
    methodDefinition.writeTo(baksmaliWriter)
    return stringWriter.toString()
}

fun Instruction.toSmaliString(
    classDef: ClassDef,
    method: Method,
): String? {
    val stringWriter = StringWriter()
    val baksmaliWriter = BaksmaliWriter(stringWriter, null)
    val methodDefinition = method.toMethodDefinition(classDef) ?: return null
    val methodItem: MethodItem =
        InstructionMethodItemFactory.makeInstructionFormatMethodItem(methodDefinition, 0, this)
    methodItem.writeTo(baksmaliWriter)
    return stringWriter.toString()
}
