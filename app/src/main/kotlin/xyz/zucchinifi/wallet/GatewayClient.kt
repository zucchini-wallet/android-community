package xyz.zucchinifi.wallet

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileNotFoundException
import java.net.URL
import java.security.KeyStore
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.net.ssl.HttpsURLConnection
import org.json.JSONObject

internal object GatewayKeys {
    init { System.loadLibrary("zucchini_android") }
    external fun publicKey(seed: ByteArray): ByteArray?
    external fun sign(seed: ByteArray, message: ByteArray): ByteArray?
    external fun verify(key: ByteArray, message: ByteArray, signature: ByteArray): Boolean
}

internal fun gatewayJson(vararg pairs: Pair<String, Any>): JSONObject =
    JSONObject().apply { pairs.forEach { (key, value) -> put(key, value) } }

internal fun JSONObject.text(key: String): String = (get(key) as? String)?.takeIf {
    it.isNotEmpty() && it.length <= 8192 && it.none(Char::isISOControl)
} ?: throw IllegalStateException("The service returned an invalid response.")

internal fun JSONObject.objects(key: String, limit: Int): List<JSONObject> {
    val array = getJSONArray(key)
    check(array.length() <= limit)
    return List(array.length()) { array.getJSONObject(it) }
}

internal fun gatewayNow(): Long = System.currentTimeMillis() / 1000
internal fun gatewayBase64(data: ByteArray): String = Base64.getUrlEncoder().withoutPadding().encodeToString(data)
internal fun gatewayId(s: String): Boolean = s.length == 36 && runCatching { UUID.fromString(s).toString() == s.lowercase() }.getOrDefault(false)

internal class GatewayVault(private val context: Context) {
    private fun storageKey(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val alias = "zucchini.gateway.local.v1"
        return store.getKey(alias, null) as SecretKey? ?: KeyGenerator.getInstance("AES", "AndroidKeyStore").apply {
            init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256).build())
        }.generateKey()
    }

    private fun file(name: String): AtomicFile {
        val id = gatewayBase64(MessageDigest.getInstance("SHA-256").digest(name.toByteArray()))
        return AtomicFile(File(context.noBackupFilesDir, "gateway-$id"))
    }

    fun read(name: String): ByteArray? = synchronized(lock) {
        val sealed = try { file(name).readFully() } catch (_: FileNotFoundException) { return@synchronized null }
        check(sealed.size in 28..1_048_576)
        Cipher.getInstance("AES/GCM/NoPadding").run {
            init(Cipher.DECRYPT_MODE, storageKey(), GCMParameterSpec(128, sealed.copyOfRange(0, 12)))
            updateAAD(name.toByteArray())
            doFinal(sealed, 12, sealed.size - 12)
        }
    }

    fun write(name: String, bytes: ByteArray) = synchronized(lock) {
        require(bytes.size <= 1_048_548)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply {
            init(Cipher.ENCRYPT_MODE, storageKey())
            updateAAD(name.toByteArray())
        }
        val destination = file(name)
        val stream = destination.startWrite()
        try {
            stream.write(cipher.iv)
            stream.write(cipher.doFinal(bytes))
            destination.finishWrite(stream)
        } catch (failure: Throwable) { destination.failWrite(stream); throw failure }
    }

    fun delete(name: String) = synchronized(lock) { file(name).delete() }
    fun installationSeed(): ByteArray = synchronized(lock) {
        read("installation.v1") ?: ByteArray(32).also { SecureRandom().nextBytes(it); write("installation.v1", it) }
    }
    companion object { val lock = Any() }
}

internal class GatewayFailure(val status: Int, val code: String) : Exception(when (code) {
    "session_limit_reached" -> "Too many active wallet sessions. Try again in 15 minutes."
    "gateway_policy_refresh" -> "The service is updating. Try again shortly."
    "client_not_allowed" -> "The gateway has not enabled this Android build yet."
    "swap_provider_unavailable" -> "The swap provider is unavailable. Try again later."
    "intents_private_quote_unavailable" ->
        "A quote is not available for this asset and amount right now. Try another amount or asset."
    "intents_private_session_expired", "intents_private_provider_unavailable", "intents_private_rate_limited" ->
        "Private Intents is temporarily unavailable. Your saved history is still available."
    "swap_amount_below_provider_minimum" -> "Increase the amount to meet the swap minimum."
    "peer_buy_checkout_unavailable" -> "This payment method is listed on Peer. Checkout is currently unavailable."
    "peer_buy_invalid_response" -> "Peer returned an unexpected quote. Try a different amount or check again later."
    "invalid_recipient", "invalid_refund_address" -> "Check the address for the selected network."
    "intents_insufficient_balance" -> "Insufficient balance."
    "intents_private_quote_deadline_expired",
    "intents_payment_window_closed" -> "This quote expired. Review a new payment."
    "intents_recovery_required" -> "Check the existing payment in history before continuing."
    "swaps_unavailable", "buys_unavailable" -> "This service is currently unavailable."
    else -> "The gateway could not complete this request. Try again."
})

/** A single Android installation signs a fixed, time-limited gateway challenge. No wallet key is used. */
internal class GatewayClient(context: Context) {
    val vault = GatewayVault(context.applicationContext)
    private val id = context.packageName
    private val debug = id == "xyz.zucchinifi.wallet.community.debug"
    private val official = id == "xyz.zucchinifi.wallet"
    val callbackScheme = when {
        official -> "zucchini"
        debug -> "zucchini.community.testing"
        else -> "zucchini.community"
    }
    private val host = if (official) "api.zucchinifi.xyz" else "staging.example.invalid"
    val origin get() = "https://$host/v1/"
    val nearCatalog by lazy { NearCatalog(context.resources.openRawResource(R.raw.intents_assets_v1).bufferedReader().use { it.readText() }) }
    fun installationPublicKey(): String {
        val seed = vault.installationSeed()
        return try { gatewayBase64(checkNotNull(GatewayKeys.publicKey(seed))) } finally { seed.fill(0) }
    }
    @Suppress("DEPRECATION")
    private val version = context.packageManager.getPackageInfo(id, 0).versionName ?: error("Missing app version")
    private val sessions = GatewayInstallationSessions(vault, "$id/$host")
    init { require(debug || official || id == "xyz.zucchinifi.wallet.community") }

    private fun credential(): String {
        val publicKey = installationPublicKey()
        return sessions.get(version, publicKey) { newSession(publicKey) }
    }

    private fun newSession(expectedKey: String): JSONObject {
        val key = vault.installationSeed()
        try {
            val publicKey = checkNotNull(GatewayKeys.publicKey(key))
            check(gatewayBase64(publicKey) == expectedKey)
            val challenge = http("auth/challenges", gatewayJson("appId" to id, "appVersion" to version,
                "platform" to "android", "installationPublicKey" to gatewayBase64(publicKey)))
            val message = checkChallenge(challenge, id, version, gatewayNow())
            val signature = checkNotNull(GatewayKeys.sign(key, message.toByteArray()))
            val result = http("auth/sessions", gatewayJson("challengeId" to challenge.text("challengeId"),
                "signature" to gatewayBase64(signature)))
            val session = result.getJSONObject("session")
            check(session.text("appId") == id && session.text("appVersion") == version && session.text("platform") == "android")
            check(gatewayId(session.text("sessionId")))
            val granted = session.getJSONArray("capabilities")
            check(granted.length() == capabilities.size && List(granted.length()) { granted.getString(it) }.toSet() == capabilities)
            return gatewayJson("token" to result.text("token"), "expires" to session.getLong("expiresAt"))
        } finally { key.fill(0) }
    }

    fun request(path: String, body: JSONObject? = null): JSONObject {
        require(path in if (body == null) reads else writes)
        if (!official) throw GatewayFailure(403, "client_not_allowed")
        val first = credential()
        return try { http(path, body, first) } catch (failure: GatewayFailure) {
            if (failure.status != 401 || failure.code != "invalid_session") throw failure
            sessions.invalidate(first)
            http(path, body, credential())
        }
    }

    private fun http(path: String, body: JSONObject?, token: String? = null): JSONObject {
        val conn = URL("https://$host/v1/$path").openConnection() as HttpsURLConnection
        try {
            conn.instanceFollowRedirects = false
            conn.useCaches = false
            conn.connectTimeout = 12_000
            conn.readTimeout = 24_000
            conn.setRequestProperty("Accept", "application/json")
            token?.let { conn.setRequestProperty("Authorization", "Bearer $it") }
            if (body != null) {
                val bytes = body.toString().toByteArray()
                require(bytes.size <= 65_536)
                conn.requestMethod = "POST"
                conn.doOutput = true
                conn.setRequestProperty("Content-Type", "application/json")
                conn.setFixedLengthStreamingMode(bytes.size)
                conn.outputStream.use { it.write(bytes) }
            }
            val status = conn.responseCode
            val max = if (path == "intents/private/assets") 1_048_576 else 131_072
            check(conn.contentLengthLong <= max)
            val input = if (status in 200..299) conn.inputStream else conn.errorStream
            val data = ByteArrayOutputStream()
            input?.use { stream ->
                val buffer = ByteArray(8192)
                while (true) {
                    val read = stream.read(buffer)
                    if (read == -1) break
                    check(data.size() + read <= max)
                    data.write(buffer, 0, read)
                }
            }
            val raw = data.toString("UTF-8")
            if (status !in 200..299) throw GatewayFailure(status, runCatching {
                JSONObject(raw).getJSONObject("error").getString("code")
            }.getOrDefault("unavailable"))
            return JSONObject(raw)
        } finally { conn.disconnect() }
    }

    companion object {
        private val capabilities = setOf("buys:create", "buys:sponsor", "buys:track", "public:read", "swaps:quote", "swaps:track", "tips:resolve")
        private val reads = setOf("swaps/assets", "buys/settlement/availability", "intents/capabilities", "intents/private/assets", "intents/confidential/session")
        private val writes = setOf("swaps/quotes", "swaps/status", "swaps/deposits", "buys/availability", "buys/orders", "buys/quotes", "buys/status", "buys/intents/sponsor", "buys/intents/cancel",
            "buys/settlement/prepare", "buys/settlement/submit", "buys/settlement/status", "buys/settlement/recover", "tips/resolve", "registry/x/resolve", "registry/x/start", "registry/x/complete",
            "intents/confidential/session", "intents/confidential/session/revoke", "intents/confidential/account", "intents/confidential/operations/status",
            "intents/confidential/quotes", "intents/confidential/operations/ownership-challenge",
            "intents/confidential/operations/prepare", "intents/confidential/operations/submit",
            "intents/confidential/operations/deposit", "intents/confidential/operations/cancel")
        fun checkChallenge(challenge: JSONObject, id: String, version: String, now: Long): String {
            val nonce = challenge.text("challenge")
            val challengeId = challenge.text("challengeId")
            val expiry = challenge.getLong("expiresAt")
            check(gatewayId(challengeId) && nonce.matches(Regex("[A-Za-z0-9_-]{43}")) && expiry in now + 1..now + 600)
            val expected = "zucchini-gateway-session:v1\nchallenge-id:$challengeId\nchallenge:$nonce\nplatform:android\napp-id:$id\napp-version:$version\nexpires-at:$expiry"
            check(challenge.getString("message") == expected)
            return expected
        }
    }
}
