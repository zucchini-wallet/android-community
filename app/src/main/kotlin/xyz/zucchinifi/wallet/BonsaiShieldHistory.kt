package xyz.zucchinifi.wallet

import android.content.Context
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Local presentation labels, separate from the native signing and recovery records.
 * GatewayVault is the existing on-device Keystore / atomic file helper. Its record
 * name is authenticated and hashed for disk. This feature makes no gateway calls.
 */
internal class BonsaiShieldHistory(context: Context, network: String, fingerprint: String) {
    private val vault = GatewayVault(context.applicationContext)
    private val record = "bonsai-shields.v1/$network/$fingerprint"

    private fun read(): Set<String> {
        val data = vault.read(record) ?: return emptySet()
        return try {
            require(data.size <= LIMIT * 65)
            val ids = data.toString(Charsets.US_ASCII).split('\n')
            require(ids.size <= LIMIT && ids.all(::isZcashTxId))
            ids.toSet()
        } finally { data.fill(0) }
    }

    suspend fun load(): Set<String> = withContext(Dispatchers.IO) { read() }

    suspend fun remember(id: String) = withContext(Dispatchers.IO) {
        require(isZcashTxId(id))
        synchronized(GatewayVault.lock) {
            val ids = read()
            if (id !in ids) {
                val data = (ids + id).toList().takeLast(LIMIT).joinToString("\n").toByteArray(Charsets.US_ASCII)
                try { vault.write(record, data) } finally { data.fill(0) }
            }
        }
    }

    fun clear() = vault.delete(record)

    private companion object { const val LIMIT = 500 }
}
