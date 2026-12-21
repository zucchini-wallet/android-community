package xyz.zucchinifi.wallet

import org.json.JSONObject
import java.math.BigDecimal

internal data class NearSession(val id: String, val account: String, val publicKey: String, val balance: JSONObject, val authorized: Boolean) {
    val pending get() = balance.opt("pendingOperationId") as? String
    fun available(asset: String) = balance.objects("balances", 512).firstOrNull { it.text("assetId") == asset }?.text("balanceAtomic") ?: "0"
}

internal object NearPrivateSessionChecks {
    // Login uses the current intents.near salt. Payments use the private intents.far ledger salt.
    private val loginSalt = Regex("[0-9a-f]{8}")
    private val accountName = Regex("[a-z0-9]+(?:[._-][a-z0-9]+)*")

    fun challenge(value: JSONObject, now: Long): String {
        val salt = value.text("currentSalt")
        check(value.getInt("version") == 1 && loginSalt.matches(salt) &&
            value.getLong("issuedAtEpochSeconds") in now - 120..now + 30)
        return salt
    }

    fun account(response: JSONObject, account: String, publicKey: String, now: Long): Boolean {
        check(response.getInt("version") == 1 && response.text("ledger") == "confidential" &&
            response.getInt("identityVersion") == 2 && response.text("network") == "mainnet" &&
            response.text("verifierContract") == "intents.far" && response.text("currentSalt") == "e110f317" &&
            response.text("accountId") == account && response.text("publicKey") == publicKey &&
            response.getLong("updatedAtEpochSeconds") in now - 120..now + 30)
        // The private service has no public block height or separate authorized flag. A validated
        // account response is bound to its authenticated read session, never a payment approval.
        val height = response.opt("blockHeight")
        check(!response.has("blockHeight") || height == 0 || height == 0L)
        val rows = response.objects("balances", 512)
        check(rows.distinctBy { it.text("assetId") }.size == rows.size && rows.all {
            canonicalAsset(it.text("assetId")) && NearChecks.amount(it.text("balanceAtomic"))
        })
        check(response.isNull("pendingOperationId") || gatewayId(response.text("pendingOperationId")))
        if (!response.has("authorized")) return true
        return response.opt("authorized") as? Boolean ?: error("Invalid private account authorization.")
    }

    private fun canonicalAsset(id: String): Boolean {
        if (id.length > 512) return false
        val parts = id.split(':', limit = 3)
        if (parts.size < 2 || parts[1].length !in 2..64 || !accountName.matches(parts[1])) return false
        return when (parts[0]) {
            "nep141" -> parts.size == 2
            "nep245" -> parts.size == 3 && parts[2].length in 1..256 && parts[2].all { it.code in 33..126 }
            else -> false
        }
    }
}

// A read can acquire one fresh session after a 401. Never replay a reservation,
// prepare, signature, deposit, submission or cancellation on a transport failure.
internal fun <T> retryPrivateRead(readOnly: Boolean, call: () -> T): T = try {
    call()
} catch (failure: GatewayFailure) {
    if (!readOnly || failure.status != 401 || failure.code != "intents_private_session_expired") throw failure
    call()
}

// Both challenge and login read current_salt before a session is issued. Retry
// that preflight once with a fresh proof. Never put account or payment work here.
internal fun acquirePrivateSessionId(login: () -> String): String {
    if (Thread.currentThread().isInterrupted) throw InterruptedException()
    return try {
        login()
    } catch (failure: GatewayFailure) {
        if (failure.status != 503 || failure.code != "intents_rpc_unavailable") throw failure
        try {
            Thread.sleep(250)
        } catch (interrupted: InterruptedException) {
            Thread.currentThread().interrupt()
            throw interrupted
        }
        if (Thread.currentThread().isInterrupted) throw InterruptedException()
        login()
    }
}

internal fun <T> GatewayOperations.withPrivateSession(readOnly: Boolean = false, action: (NearSession) -> T): T =
    retryPrivateRead(readOnly) { privateSessionOnce(action) }

private fun <T> GatewayOperations.privateSessionOnce(action: (NearSession) -> T): T {
    check(network == "mainnet")
    val metadata = native("intentsSignerMetadata", "identityVersion" to 2)
    val account = metadata.text("accountId")
    val pk = metadata.text("publicKey")
    check(metadata.getInt("version") == 2 && metadata.text("derivationPath") == "m/44'/397'/0'/0/0" &&
        metadata.text("standard") == "erc191" && metadata.text("network") == "mainnet" &&
        account.matches(Regex("0x[0-9a-f]{40}")) && pk.startsWith("secp256k1:"))
    val sid = acquirePrivateSessionId {
        val challenge = gateway.request("intents/confidential/session")
        val salt = NearPrivateSessionChecks.challenge(challenge, gatewayNow())
        val proof = native("signConfidentialSessionProof", "identityVersion" to 2, "ledger" to "confidential", "message" to salt)
        val login = gateway.request("intents/confidential/session", gatewayJson("accountId" to account, "publicKey" to pk, "signedData" to proof))
        val sid = login.text("sessionId")
        check(login.getInt("version") == 1 && login.text("ledger") == "confidential" && login.getInt("identityVersion") == 2 &&
            login.text("accountId") == account && login.text("publicKey") == pk && login.text("currentSalt") == salt &&
            gatewayId(sid) && login.getLong("expiresAtEpochSeconds") in gatewayNow()+1..gatewayNow()+330)
        sid
    }
    try {
        val balance = gateway.request("intents/confidential/account", gatewayJson("sessionId" to sid, "accountId" to account, "publicKey" to pk))
        val authorized = NearPrivateSessionChecks.account(balance, account, pk, gatewayNow())
        val session = NearSession(sid, account, pk, balance, authorized)
        return action(session)
    } finally { runCatching { gateway.request("intents/confidential/session/revoke", gatewayJson("sessionId" to sid)) } }
}

internal data class PrivateHoldings(val assets: List<GatewayAsset>, val balances: Map<String, String>, val total: BigDecimal?, val pendingId: String?, val availableZec: Long?)

internal fun GatewayOperations.privateBalances(): PrivateHoldings {
    val catalog = assets(privateCatalog = true).filter { gateway.nearCatalog.matches(it) }
    val status = native("status")
    return withPrivateSession(readOnly = true) { session ->
        val balances = session.balance.objects("balances", 512).associate { it.text("assetId") to it.text("balanceAtomic") }.filterValues { it != "0" }
        val known = catalog.associateBy { it.id }
        var total: BigDecimal? = BigDecimal.ZERO
        for ((id, amount) in balances) {
            val asset = known[id]
            total = asset?.price?.let { price -> total?.plus(asset.format(amount).toBigDecimal() * price) }
        }
        PrivateHoldings(catalog, balances, total, session.pending, status.opt("spendableZatoshis").let { (it as? Number)?.toLong() })
    }
}
