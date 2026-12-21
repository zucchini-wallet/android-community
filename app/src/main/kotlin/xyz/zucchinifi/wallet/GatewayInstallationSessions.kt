package xyz.zucchinifi.wallet

import org.json.JSONObject

/** All gateway clients for the same installation share one short-lived, Keystore-encrypted session. */
internal class GatewayInstallationSessions(private val vault: GatewayVault, origin: String) {
    private val record = "session.v1/$origin"

    private fun read(): JSONObject? {
        val bytes = vault.read(record) ?: return null
        return try { runCatching { JSONObject(bytes.toString(Charsets.UTF_8)) }.getOrNull() }
        finally { bytes.fill(0) }
    }

    fun get(version: String, publicKey: String, issue: () -> JSONObject): String = synchronized(lock) {
        val cached = read()
        val now = gatewayNow()
        if (cached != null && cached.optString("version") == version && cached.optString("publicKey") == publicKey &&
            cached.optLong("expires") in (now + 31)..(now + 3600) && cached.optString("token").matches(tokenPattern)) {
            return@synchronized cached.getString("token")
        }
        val session = issue()
        val token = session.text("token")
        check(token.matches(tokenPattern) && session.getLong("expires") in (gatewayNow() + 1)..(gatewayNow() + 3600))
        val bytes = session.put("version", version).put("publicKey", publicKey).toString().toByteArray()
        try { vault.write(record, bytes) } finally { bytes.fill(0) }
        token
    }

    fun invalidate(rejected: String) = synchronized(lock) {
        // A delayed 401 from another request must not evict a newer credential.
        if (read()?.optString("token") == rejected) vault.delete(record)
    }

    companion object {
        private val lock = Any()
        private val tokenPattern = Regex("[A-Za-z0-9_-]{32,256}")
    }
}
