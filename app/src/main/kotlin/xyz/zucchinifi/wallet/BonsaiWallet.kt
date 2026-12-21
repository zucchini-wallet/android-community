package xyz.zucchinifi.wallet

import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import org.json.JSONObject

/** The native bridge derives both fields from account zero on the requested network.
 * Its v0 Unified Address always contains the Orchard receiver used by Ironwood.
 * Prefix checks here are only a UI guard. The engine validates and binds the full UA.
 */
internal fun ZcashSnapshot.shieldAccount(network: String): BonsaiWallet.Account? {
    if (receivers["unified"] != address) return null
    return BonsaiWallet.Account(address, tip?.takeIf { synced && it == height && uncertainTx == null })
        .takeIf { it.matches(network) }
}

/**
 * Disposable view of the current session's Bonsai account. All secrets, receiver issuance,
 * UTXO validation, signing and the durable recovery record stay in the native engine.
 * The normal wallet sync must never opt the user into transparent address queries.
 */
internal class BonsaiWallet(
    private val network: String,
    private val call: suspend (String, JSONObject) -> JSONObject,
    private val action: (suspend () -> Unit) -> Unit,
    private val history: BonsaiShieldHistory? = null,
    private val account: () -> Account? = { null },
    private val ready: () -> Boolean,
) {
    data class Account(val address: String, val currentHeight: Long?) {
        fun matches(network: String) = when (network) {
            "mainnet" -> address.startsWith("u1")
            "testnet" -> address.startsWith("utest1")
            else -> false
        } && address.length <= 1024 && address.none { it.isWhitespace() }
    }
    data class Pending(val txid: String, val recipient: String, val amount: Long, val fee: Long,
                       val expiryHeight: Long, val unknown: Boolean)
    data class Status(val active: Boolean, val pending: Pending?, val confirmedTxid: String?)
    data class Balance(val address: String, val total: Long, val spendable: Long, val height: Long)
    data class Review(val id: String, val recipient: String, val amount: Long, val fee: Long,
                      val change: Long, val expiresAt: Long, val source: Balance,
                      val shielding: Boolean) {
        val debit get() = amount + fee
        val remainingPublic get() = source.total - debit
    }
    private var shields by mutableStateOf(emptySet<String>())
    fun isShield(txid: String) = txid in shields
    val canShield get() = ready() && balance?.let { target(it) } != null && status?.pending == null

    private fun target(scan: Balance): Account? = account()?.takeIf {
        it.matches(network) && it.currentHeight == scan.height && checked === scan &&
            status?.active == true && scan.height >= (activationHeight ?: Long.MAX_VALUE)
    }

    // Only the native signed record for an exact match to our UA can label a transaction.
    // A public spend, a matching value, or an unclassified confirmed txid is insufficient.
    private suspend fun accept(value: Status) {
        status = value
        val p = value.pending ?: return
        val own = account() ?: return
        if (!value.active || !own.matches(network) || p.recipient != own.address ||
            p.amount <= 0 || p.fee <= 0 || p.txid in shields) return
        shields = shields + p.txid
        try { history?.remember(p.txid) }
        catch (e: CancellationException) { throw e }
        catch (_: Exception) { /* Optional label failure must never report a failed payment. */ }
    }

    var activationHeight by mutableStateOf<Long?>(null)
        private set
    var status by mutableStateOf<Status?>(null)
        private set
    var balance by mutableStateOf<Balance?>(null)
        private set
    // Session-only. A scan may be reused for display within a single verified chain tip.
    // Never restore a spend review or repeat a public query just by navigating.
    var checked by mutableStateOf<Balance?>(null)
        private set
    data class LastKnown(val total: Long, val timestamp: Long)
    var lastKnown by mutableStateOf<LastKnown?>(null)
        private set
    var review by mutableStateOf<Review?>(null)
        private set

    fun leave() {
        review = null
        balance = null
    }

    fun invalidate() {
        checked = null
        if (review == null) balance = null
    }

    fun reopen(tip: Long?) {
        if (review == null && ready()) balance = checked?.takeIf { it.height == tip }
    }

    fun clear() {
        leave()
        checked = null
        lastKnown = null
        status = null
        activationHeight = null
        shields = emptySet()
    }

    private fun JSONObject.number(key: String, max: Long = 2_100_000_000_000_000L): Long {
        val value = get(key)
        require(value is Int || value is Long)
        return (value as Number).toLong().also { require(it in 0..max) }
    }

    private fun JSONObject.text(key: String) = (get(key) as String).also { require(it.isNotBlank()) }

    private fun readStatus(json: JSONObject): Status {
        val pending = if (json.get("pending") == JSONObject.NULL) null else with(json.getJSONObject("pending")) {
            val state = text("status")
            require(state == "unknown" || state == "submitted")
            Pending(text("txid").also { require(isZcashTxId(it)) }, text("recipient"),
                number("amountZatoshis"), number("feeZatoshis"), number("expiryHeight", UInt.MAX_VALUE.toLong()),
                state == "unknown")
        }
        val confirmed = if (json.isNull("lastConfirmedTxid")) null else json.text("lastConfirmedTxid").also {
            require(isZcashTxId(it))
        }
        return Status(json.get("active") as Boolean, pending, confirmed)
    }

    private suspend fun local(): Status {
        val result = call("bonsaiStatus", JSONObject())
        activationHeight = result.number("activationHeight", UInt.MAX_VALUE.toLong()).also { require(it > 0) }
        return readStatus(result)
    }

    // Read the recovery marker once per unlocked session without a public RPC query.
    // Failure here must not prevent the normal shielded wallet from synchronizing.
    suspend fun checkRecovery() {
        try { shields = history?.load().orEmpty() }
        catch (e: CancellationException) { throw e }
        catch (_: Exception) { /* Read-only fallback to native status. */ }
        try {
            accept(local())
        } catch (failure: Exception) {
            if (failure is CancellationException) throw failure
            // Visiting the Bonsai page retries the local check and shows any error.
            status = null
        }
    }

    fun load() = action {
        check(review == null)
        invalidate()
        accept(local())
    }

    fun scan(consent: Boolean) = action {
        check(consent && ready() && review == null)
        invalidate()
        val json = call("bonsaiScan", JSONObject().put("allowTransparent", true).put("confirm", true))
        val updated = readStatus(json)
        accept(updated)
        if (updated.active) {
            val total = json.number("totalZatoshis")
            val address = json.text("address")
            require(address.startsWith(if (network == "mainnet") "tu1" else "tutest1"))
            val result = Balance(address, total, json.number("spendableZatoshis", total),
                json.number("height", UInt.MAX_VALUE.toLong()))
            balance = result
            checked = result
            if (updated.pending == null) lastKnown = LastKnown(total, System.currentTimeMillis())
        }
    }

    fun prepare(recipient: String, amount: String, maximum: Boolean) =
        prepareSpend(recipient.trim(), amount, maximum)

    // This entry point takes no destination from the screen, clipboard or a payment URI.
    fun prepareShield(amount: String, maximum: Boolean) = prepareSpend(null, amount, maximum)

    private fun prepareSpend(recipient: String?, amount: String, maximum: Boolean) = action {
        val scan = checkNotNull(balance)
        val available = scan.spendable
        check(ready() && checked === scan && available > 0 && status?.active == true && status?.pending == null && review == null)
        val shielding = recipient == null
        val address = recipient ?: checkNotNull(target(scan)) { STALE_SHIELD }.address
        require(address.isNotEmpty() && address.length <= 1024)
        val fields = JSONObject().put("allowTransparent", true).put("recipient", address)
        val requested = if (maximum) null else requireNotNull(ZcashAmount.parse(amount))
        require(requested == null || requested < available) { "Leave room for the network fee or use MAX." }
        if (maximum) fields.put("value", "max") else fields.put("amountZatoshis", requested)
        val result = call("bonsaiReview", fields)
        val proposal = Review(result.text("proposalId"), result.text("recipient"),
            result.number("amountZatoshis", available), result.number("feeZatoshis", available),
            result.number("changeZatoshis", available),
            SystemClock.elapsedRealtime() + result.number("expiresInSeconds", 120) * 1000,
            scan, shielding)
        if (shielding) check(target(scan)?.address == address &&
            result.number("targetHeight", UInt.MAX_VALUE.toLong()) == scan.height + 1) { STALE_SHIELD }
        check(ready() && checked === scan && proposal.recipient == address && proposal.amount > 0 && proposal.fee > 0 &&
            proposal.amount + proposal.fee + proposal.change <= available &&
            (if (maximum) proposal.change == 0L else proposal.amount == requested)) {
            "The transfer review did not match this payment."
        }
        review = proposal
    }

    fun cancel() {
        val current = review ?: return
        action {
            review = null
            call("bonsaiCancel", JSONObject().put("proposalId", current.id))
        }
    }

    private suspend fun submit(operation: String, fields: JSONObject) {
        invalidate()
        status = null
        try {
            accept(readStatus(call(operation, fields.put("allowTransparent", true).put("confirm", true))))
        } catch (failure: Exception) {
            if (failure is CancellationException) throw failure
            // An interrupted call may already have signed. Read the durable record only.
            accept(local())
            throw failure
        }
    }

    fun approve(id: String) {
        val proposal = review ?: return
        if (proposal.id != id) return
        action {
            check(review === proposal && ready() && status?.pending == null)
            if (proposal.shielding) {
                // Read the current local session again after device authorization. This cannot
                // refresh the quote or change the displayed destination under the user's feet.
                val fresh = ZcashSnapshot.read(call("status", JSONObject()), network).shieldAccount(network)
                check(fresh != null && fresh.address == proposal.recipient && fresh == target(proposal.source) &&
                    ready() && review === proposal && status?.pending == null) { STALE_SHIELD }
            }
            check(checked === proposal.source && balance === proposal.source && status?.active == true) {
                "Sync Zcash and review the Bonsai payment again."
            }
            review = null
            check(SystemClock.elapsedRealtime() < proposal.expiresAt) {
                "This review expired. Review the payment again."
            }
            submit("bonsaiApprove", JSONObject().put("proposalId", id))
        }
    }

    fun retry(txid: String) {
        val pending = status?.pending ?: return
        val scan = balance ?: return
        if (!pending.unknown || pending.txid != txid || scan.height >= pending.expiryHeight) return
        action {
            check(ready() && review == null && balance === scan)
            val current = local()
            accept(current)
            if (current.active && current.pending == pending) {
                submit("bonsaiRetry", JSONObject().put("txid", txid))
            }
        }
    }

    private companion object {
        const val STALE_SHIELD = "Your wallet changed. Sync and review shielding again."
    }
}
