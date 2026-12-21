package xyz.zucchinifi.wallet

import org.json.JSONArray
import org.json.JSONObject
import java.math.BigDecimal

internal enum class ZcashSection { Home, Receive, Send, Activity, Assets, Shielded, PublicFunds, Bonsai, TxDetail, Review }

internal object ZcashAmount {
    const val MAX_ZATOSHIS = 2_100_000_000_000_000L
    private val decimalAmount = Regex("[0-9]{1,8}(?:\\.[0-9]{1,8})?")

    fun parse(text: String): Long? {
        if (!decimalAmount.matches(text)) return null
        return text.toBigDecimal().movePointRight(8).longValueExact().takeIf { it in 1..MAX_ZATOSHIS }
    }

    fun format(zatoshis: Long): String = BigDecimal.valueOf(zatoshis, 8).stripTrailingZeros().toPlainString()
}

private val txHashPattern = Regex("[a-fA-F0-9]{64}")
internal fun isZcashTxId(value: String) = txHashPattern.matches(value)

private fun JSONObject.textOrNull(key: String): String? = (opt(key) as? String)?.takeIf(String::isNotEmpty)
private fun JSONObject.integerOrNull(key: String): Long? {
    if (isNull(key)) return null
    val number = get(key)
    require(number is Int || number is Long) { "Invalid amount from the wallet engine." }
    return (number as Number).toLong()
}

private fun JSONArray.items(): List<String> = List(length()) { getString(it) }

internal data class ZcashTransaction(
    val id: String,
    val amount: Long?,
    val fee: Long?,
    val status: String,
    val minedHeight: Long?,
    val memos: List<String>,
    val shielding: Boolean,
) {
    companion object {
        fun read(json: JSONObject) = ZcashTransaction(
            json.getString("txid").also { require(isZcashTxId(it)) },
            json.integerOrNull("amountZatoshis"), json.integerOrNull("feeZatoshis"),
            json.getString("status"), json.integerOrNull("minedHeight"),
            json.optJSONArray("memos")?.items().orEmpty(), json.optBoolean("shielding"),
        )
    }
}

// Used only for hints and preflight restrictions. The engine validates network and checksum.
internal fun String.isTexRecipient() = startsWith("tex1", ignoreCase = true) || startsWith("textest1", ignoreCase = true)

internal fun String.isBonsaiRecipient() = startsWith("tu1", ignoreCase = true) || startsWith("tutest1", ignoreCase = true)

internal data class TexRefund(val address: String, val balance: Long)

internal data class ZcashSnapshot(
    val address: String, val available: Long?, val total: Long?, val synced: Boolean,
    val birthday: Long, val height: Long?, val tip: Long?, val receivers: Map<String, String>,
    val pools: Map<String, Long?>, val transparentEnabled: Boolean, val transparentSynced: Boolean,
    val transactions: List<ZcashTransaction>, val uncertainTx: String?, val publicAccounts: Map<String, String>,
    val legacySpendable: Long?, val texFundingTx: String?, val texStage: String?,
    val expiredTexTx: String?, val texRefundHeight: Long?, val texRefunds: List<TexRefund>,
    val ironwoodSpendable: Long?, val uncertainNearFunding: Boolean = false,
) {
    // Keep uncertainTx set for the ordinary spending lock. Only NEAR recovery can
    // revalidate the gateway capability and funding registration before broadcast.
    fun canRetryFromActivity(txid: String, funding: String?) = !uncertainNearFunding &&
        uncertainTx == txid && isZcashTxId(txid) && texFundingTx == funding

    val transparentReady get() = synced && transparentEnabled && transparentSynced &&
        (legacySpendable ?: 0) > 0 && receivers["transparent"] != null
    val refundScanCurrent get() = synced && tip != null && texRefundHeight == tip

    companion object {
        fun read(json: JSONObject, network: String): ZcashSnapshot {
            require(json.getString("network") == network) { "Wallet data belongs to another network." }
            val receivers = json.getJSONObject("receivers")
            val pools = json.getJSONObject("perPoolZatoshis")
            val discovery = json.getJSONObject("transparentDiscovery")
            val accounts = json.getJSONObject("publicAccounts")
            val transactions = json.getJSONArray("transactions")
            val uncertain = if (json.textOrNull("lastSubmissionStatus") == "submission_unknown") {
                json.getString("lastSubmissionTxid").also { require(isZcashTxId(it)) }
            } else null
            val context = json.optJSONObject("lastSubmissionContext")
            val nearFunding = uncertain != null && context != null &&
                context.opt("kind") == "intents_funding" && context.opt("ledger") == "confidential"
            val stage = json.textOrNull("lastTexStage")
            val expired = if (stage == "expired") json.getString("lastSubmissionTxid").also {
                require(uncertain == null && isZcashTxId(it))
            } else null
            val fundingTx = json.textOrNull("lastTexFundingTxid")
            if (fundingTx != null) {
                require(isZcashTxId(fundingTx) && fundingTx != (expired ?: uncertain))
                require(expired != null || (uncertain != null && (stage == "funding" || stage == "delivery")))
            } else require(stage == null)
            val refunds = json.optJSONArray("texRefunds") ?: JSONArray()
            return ZcashSnapshot(
                json.getString("address"), json.integerOrNull("spendableZatoshis"), json.integerOrNull("balanceZatoshis"),
                json.getBoolean("synchronized"), json.getLong("birthdayHeight"), json.integerOrNull("syncedHeight"),
                json.integerOrNull("tipHeight"), receivers.keys().asSequence().mapNotNull { key ->
                    receivers.textOrNull(key)?.let { key to it }
                }.toMap(), pools.keys().asSequence().associateWith { pools.integerOrNull(it) },
                discovery.getBoolean("enabled"), discovery.getBoolean("synchronized"),
                List(transactions.length()) { ZcashTransaction.read(transactions.getJSONObject(it)) }, uncertain,
                accounts.keys().asSequence().associateWith { accounts.getJSONObject(it).getString("address") },
                json.integerOrNull("legacySpendableZatoshis"), fundingTx, stage, expired, json.integerOrNull("texRefundHeight"),
                List(refunds.length()) {
                    val row = refunds.getJSONObject(it)
                    TexRefund(requireNotNull(row.textOrNull("address")), requireNotNull(row.integerOrNull("balanceZatoshis")))
                }.filter { it.balance > 0 },
                json.integerOrNull("ironwoodSpendableZatoshis"), uncertainNearFunding = nearFunding,
            )
        }
    }
}

internal data class ZcashProposal(
    val id: String, val kind: String, val recipient: String, val amount: Long, val fee: Long,
    val memo: String, val sourcePools: List<String>, val destinationPool: String, val expiresAt: Long,
    val sourceAddress: String?, val firstFee: Long?, val secondFee: Long?,
    val bonsaiDestination: Boolean, val shieldedChange: Long?, val sendMax: Boolean,
) {
    init {
        require(fee <= Long.MAX_VALUE - amount)
        if (bonsaiDestination) {
            require(kind == "transfer" && recipient.isBonsaiRecipient() && destinationPool == "transparent")
            require(sourceAddress == null && sourcePools == listOf("ironwood") && memo.isEmpty())
            require(fee > 0 && shieldedChange != null && shieldedChange in 0..Long.MAX_VALUE - amount - fee)
            require(!sendMax || shieldedChange == 0L)
        }
        if (firstFee != null || secondFee != null) {
            require(firstFee != null && firstFee in 1 until fee && secondFee == fee - firstFee)
            require(kind == "transfer" && recipient.isTexRecipient() && destinationPool == "transparent")
        }
    }

    companion object {
        fun read(json: JSONObject): ZcashProposal = ZcashProposal(
            json.getString("proposalId"), json.getString("kind"), json.getString("recipient"),
            requireNotNull(json.integerOrNull("amountZatoshis")).also { require(it > 0) },
            requireNotNull(json.integerOrNull("feeZatoshis")).also { require(it >= 0) },
            json.textOrNull("memo").orEmpty(), json.getJSONArray("sourcePools").items(),
            json.getString("destinationPool"), json.getLong("expiresAt"),
            json.textOrNull("sourceAddress"), json.integerOrNull("firstFeeZatoshis"), json.integerOrNull("secondFeeZatoshis"),
            json.optBoolean("bonsaiDestination"), json.integerOrNull("changeZatoshis"), json.optBoolean("sendMax"),
        )
    }
}
