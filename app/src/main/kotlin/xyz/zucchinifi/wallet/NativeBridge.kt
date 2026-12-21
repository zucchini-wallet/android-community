package xyz.zucchinifi.wallet

import org.json.JSONObject

/** Blocking application-only interface to the same Zakura wallet operations as the Apple apps. */
internal object NativeBridge {
    init {
        System.loadLibrary("zucchini_android")
    }

    class Failure(val code: String, message: String) : Exception(message)

    private external fun callBytes(request: ByteArray): ByteArray

    fun call(operation: String, fields: JSONObject = JSONObject()): JSONObject {
        // Copy the arguments so the caller can safely reuse them. Keep the operation authoritative.
        val request = JSONObject()
        fields.keys().forEach { key -> request.put(key, fields.get(key)) }
        request.put("operation", operation)
        val input = request.toString().toByteArray(Charsets.UTF_8)
        val output = try {
            callBytes(input)
        } finally {
            input.fill(0)
        }
        val reply = try {
            JSONObject(output.toString(Charsets.UTF_8))
        } finally {
            output.fill(0)
        }
        if (!reply.getBoolean("ok")) {
            val error = reply.getJSONObject("error")
            throw Failure(error.getString("code"), error.getString("message"))
        }
        return reply.getJSONObject("result")
    }
}
