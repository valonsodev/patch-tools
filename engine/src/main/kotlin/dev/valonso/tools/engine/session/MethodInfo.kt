package dev.valonso.tools.engine.session

import com.android.tools.smali.dexlib2.analysis.reflection.util.ReflectionUtils
import com.android.tools.smali.dexlib2.iface.Method
import dev.valonso.tools.engine.method.dexToJavaNameWithNestedClasses
import dev.valonso.tools.engine.method.javaAccessFlags

data class MethodInfo(
    val uniqueId: String,
    val definingClass: String,
    val name: String,
    val returnType: String,
    val parameters: List<String>,
    val accessFlags: Int,
    val className: String,
    val javaReturnType: String,
    val javaParameterTypes: List<String>,
    val javaAccessFlags: List<String>,
    val shortId: String,
    val javaSignature: String,
)

fun Method.toMethodInfo(): MethodInfo {
    val defClass = definingClass
    val methodName = name
    val retType = returnType
    val params = parameterTypes.map { it.toString() }
    val short =
        buildString {
            append(methodName)
            append('(')
            for (param in params) append(param)
            append(')')
            append(retType)
        }
    val uid = "$defClass->$short"
    val clsName = dexToJavaNameWithNestedClasses(defClass)
    val javaRet = ReflectionUtils.dexToJavaName(retType)
    val javaParams = params.map(::dexToJavaNameWithNestedClasses)
    val javaSig =
        buildString {
            append(clsName)
            append('.')
            append(methodName)
            append('(')
            javaParams.joinTo(this, separator = ", ")
            append(')')
            append(javaRet)
        }
    return MethodInfo(
        uniqueId = uid,
        definingClass = defClass,
        name = methodName,
        returnType = retType,
        parameters = params,
        accessFlags = accessFlags,
        className = clsName,
        javaReturnType = javaRet,
        javaParameterTypes = javaParams,
        javaAccessFlags = javaAccessFlags,
        shortId = short,
        javaSignature = javaSig,
    )
}
