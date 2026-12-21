package xyz.zucchinifi.wallet

import android.content.Context
import android.util.AtomicFile
import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.security.MessageDigest
import java.util.Locale

internal val supportedNetworks = listOf("mainnet", "testnet")
internal val walletLanguages = linkedMapOf("" to "System default", "en" to "English", "de" to "Deutsch",
    "es" to "Español", "fr" to "Français", "ja" to "日本語", "zh-Hans" to "简体中文", "ar" to "العربية")
internal val LocalWalletCatalog = staticCompositionLocalOf { JSONObject() }
@Composable internal fun walletText(source: String): String = LocalWalletCatalog.current.optString(source, source)

internal fun translations(context: Context, preferred: String): JSONObject {
    val systemLanguage = context.resources.configuration.locales[0].language
    val language = preferred.ifEmpty { if (systemLanguage == "zh") "zh-Hans" else systemLanguage }
    val selected = language.takeIf { it in walletLanguages && it.isNotEmpty() } ?: "en"
    return context.assets.open("locales/$selected.json").bufferedReader().use { JSONObject(it.readText()) }
}

internal class WalletRuntime(val context: Context) {
    private val root = File(context.noBackupFilesDir, "accounts")
    private val selected get() = AtomicFile(File(root, "selected-network"))

    fun network(): String {
        // Selection is a convenience preference. It never authorizes access to a key or DB.
        val stored = try { selected.openRead().bufferedReader().use { it.readLine() } }
            catch (_: IOException) { null }
        return stored?.takeIf { it in supportedNetworks } ?: "testnet"
    }

    fun select(value: String) {
        require(value in supportedNetworks)
        check(root.isDirectory || root.mkdirs())
        val file = selected
        val out = file.startWrite()
        try {
            out.write(value.toByteArray(Charsets.US_ASCII))
            file.finishWrite(out)
        } catch (e: Exception) {
            file.failWrite(out)
            throw e
        }
    }

    data class Generated(val words: String, val birthdays: JSONObject)
    data class Session(val id: String, val address: String, val fingerprint: String)
    fun generate(network: String): Generated {
        try {
            val result = NativeBridge.call("create", JSONObject().put("network", network))
            try {
                return Generated(result.getString("mnemonic"), result.getJSONObject("networkBirthdays"))
            } finally { close(result.getString("sessionId")) }
        } catch (e: NativeBridge.Failure) {
            if (e.code !in setOf("rpc_unavailable", "rpc_error", "network_unavailable", "network_error")) throw e
            // Offline creation is safe when we scan from activation, including on the other chain.
            return Generated(WalletEngine.generate(), JSONObject())
        }
    }

    private fun fingerprint(words: String): String {
        val bytes = words.toByteArray()
        val hash = try { MessageDigest.getInstance("SHA-256").digest(bytes) } finally { bytes.fill(0) }
        return hash.take(8).joinToString("") { "%02x".format(Locale.ROOT, it) }
    }

    fun rememberCreation(words: String, network: String, birthdays: JSONObject) {
        select(network)
        val fingerprint = fingerprint(words)
        for (n in supportedNetworks) {
            if (!birthdays.has(n)) continue
            val height = birthdays.getLong(n)
            require(height in (if (n == "mainnet") 419200L else 280000L)..4294967295L)
            val file = AtomicFile(File(root, "$n-$fingerprint.birthday"))
            val stream = file.startWrite()
            try { stream.write(height.toString().toByteArray(Charsets.US_ASCII)); file.finishWrite(stream) }
            catch (e: Exception) { file.failWrite(stream); throw e }
        }
    }

    fun open(words: String, network: String, birthdays: JSONObject): Session {
        require(network in supportedNetworks)
        check(root.isDirectory || root.mkdirs())
        val fingerprint = fingerprint(words)
        fun path(n: String) = File(root, "$n-$fingerprint.wallet")
        fun openFor(n: String): Session {
            val request = JSONObject().put("network", n).put("mnemonic", words)
                .put("databasePath", path(n).absolutePath)
            val saved = try {
                AtomicFile(File(root, "$n-$fingerprint.birthday")).openRead().bufferedReader()
                    .use { it.readLine()?.toLongOrNull() }
            } catch (_: java.io.FileNotFoundException) { null }
            val start = saved ?: if (birthdays.has(n)) birthdays.getLong(n) else null
            if (start != null) request.put("birthdayHeight", start)
            val result = NativeBridge.call("import", request)
            return Session(result.getString("sessionId"), result.getString("address"), fingerprint)
        }
        for (other in supportedNetworks) {
            if (other != network && birthdays.has(other) && !path(other).exists()) close(openFor(other).id)
        }
        return openFor(network)
    }

    fun remove(session: Session) {
        val fields = JSONObject().put("sessionId", session.id)
        check(NativeBridge.call("preflightRemoval", fields).getBoolean("safeToRemove"))
        for (version in listOf(1, 2)) NativeBridge.call("removeIntentsJournal", JSONObject()
            .put("sessionId", session.id).put("identityVersion", version))
        NativeBridge.call("removeIntentsJournal", JSONObject().put("sessionId", session.id)
            .put("identityVersion", 2).put("ledger", "confidential"))
        close(session.id)
        for (net in supportedNetworks) {
            BonsaiShieldHistory(context, net, session.fingerprint).clear()
            for (ext in listOf("wallet", "birthday", "contacts")) {
                val file = File(root, "$net-${session.fingerprint}.$ext")
                if (file.exists() && !file.delete()) throw IOException("Could not remove wallet data.")
            }
        }
        java.security.KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.deleteEntry("zucchini.contacts.${session.fingerprint}")
        selected.delete()
    }

    companion object {
        fun close(session: String) {
            NativeBridge.call("lock", JSONObject().put("sessionId", session))
        }
    }
}
