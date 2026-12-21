package xyz.zucchinifi.wallet

import org.json.JSONObject
import java.math.BigInteger
import java.security.MessageDigest
import java.time.Instant

internal class NearCatalog(json: String) {
    private val assets = JSONObject(json).also { require(it.getInt("version") == 1) }.objects("assets", 512).associateBy { it.text("assetId") }
    fun matches(asset: GatewayAsset): Boolean = assets[asset.id]?.let {
        it.text("symbol") == asset.symbol && it.text("blockchain") == asset.chain && it.getInt("decimals") == asset.decimals
    } ?: false
    fun checkAsset(row: JSONObject, id: String) {
        val pinned = requireNotNull(assets[id])
        check(row.text("assetId") == id && row.text("symbol") == pinned.text("symbol") && row.text("blockchain") == pinned.text("blockchain")
                && row.getInt("decimals") == pinned.getInt("decimals") && row.opt("contractAddress") == pinned.opt("contractAddress"))
    }
}

internal object NearChecks {
    // The Android package selects its gateway. A server can disable execution on
    // either build; read-only access does not imply spending support.
    fun executionEnabled(caps: JSONObject): Boolean {
        val ledger = caps.optJSONObject("confidential") ?: return false
        return caps.opt("version") == 1 && caps.opt("network") == "mainnet" &&
            caps.opt("fundingSource") == "shielded-zcash" &&
            ledger.opt("available") == true && ledger.opt("executionEnabled") == true
    }

    fun hasSubmission(wrapper: JSONObject, authorizations: List<JSONObject>): Boolean {
        val operation = wrapper.getJSONObject("operation")
        val id = operation.text("operationId")
        return !wrapper.isNull("localFunding") || !wrapper.isNull("originTransactionHash") ||
            (wrapper.optJSONArray("originTransactionHashes")?.length() ?: 0) > 0 ||
            !operation.getJSONObject("evidence").isNull("fundingTransactionHash") ||
            authorizations.any { it.text("requestId") == id }
    }

    fun requireReviewedOrder(reviewed: JSONObject, current: JSONObject) {
        val funding = reviewed.text("kind") == "fund"
        val expected = if (funding) "AWAITING_DEPOSIT" else "PREPARED"
        val evidence = current.getJSONObject("evidence")
        check(reviewed.text("operationId") == current.text("operationId") &&
            reviewed.text("state") == expected && current.text("state") == expected &&
            current.text("mode") == "execution" && evidence.isNull("fundingTransactionHash") &&
            evidence.isNull("nearTransactionHash") && evidence.isNull("confirmation") &&
            evidence.getJSONArray("destinationTransactionHashes").length() == 0 &&
            evidence.getJSONArray("refundTransactionHashes").length() == 0 &&
            current.getJSONObject("quote").text("providerSignature") == reviewed.getJSONObject("quote").text("providerSignature") &&
            (if (funding) current.isNull("authorization") else
                evidence.text("intentHash") == reviewed.getJSONObject("evidence").text("intentHash"))) {
            "Check the existing payment in history before continuing."
        }
    }

    private const val alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
    private val base = BigInteger.valueOf(58)
    private val manager = decode("reYaWhvwu8Jzo3WUM3zhn6VrhuMEF4eADL17qtRVifc")
    private val max = BigInteger.ONE.shiftLeft(128) - BigInteger.ONE
    private val aliases = mapOf(
        "1cs_v1:zec:native:coin" to GatewayOperations.ZEC,
        "1cs_v1:btc:native:coin" to "nep141:btc.omft.near",
        "1cs_v1:eth:native:coin" to "nep141:eth.omft.near",
        "1cs_v1:base:native:coin" to "nep141:base.omft.near",
        "1cs_v1:sol:native:coin" to "nep141:sol.omft.near",
        "1cs_v1:eth:erc20:0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48" to "nep141:eth-0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48.omft.near",
        "1cs_v1:base:erc20:0x833589fcd6edb6e08f4c7c32d4f71b54bda02913" to "nep141:base-0x833589fcd6edb6e08f4c7c32d4f71b54bda02913.omft.near",
        "1cs_v1:sol:spl:EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v" to "nep141:sol-5ce3bf3a31af18be40ba30f721101b4341690186.omft.near",
        "1cs_v1:eth:erc20:0xdac17f958d2ee523a2206206994597c13d831ec7" to "nep141:eth-0xdac17f958d2ee523a2206206994597c13d831ec7.omft.near",
        "1cs_v1:sol:spl:Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB" to "nep141:sol-c800a4bd850783ccb82c2b2c7e84175443606352.omft.near",
    )
    fun externalDestination(id: String) = id in aliases.values
    fun amount(text: String, positive: Boolean = false): Boolean =
        text.matches(Regex("0|[1-9][0-9]{0,38}")) && (!positive || text != "0") && text.toBigInteger() <= max

    private fun decode(s: String): ByteArray {
        require(s.length in 1..128)
        var n = BigInteger.ZERO
        for (c in s) { val i = alphabet.indexOf(c); require(i >= 0); n = n * base + i.toBigInteger() }
        return ByteArray(s.takeWhile { it == '1' }.length) + n.toByteArray().dropWhile { it == 0.toByte() }.toByteArray()
    }
    private fun encode(bytes: ByteArray): String {
        var n = BigInteger(1, bytes)
        val digits = StringBuilder()
        while (n.signum() > 0) { val (next, remainder) = n.divideAndRemainder(base); digits.append(alphabet[remainder.toInt()]); n = next }
        return "1".repeat(bytes.takeWhile { it == 0.toByte() }.size) + digits.reverse()
    }

    fun cutoff(order: JSONObject): Long {
        val quote = order.getJSONObject("quote")
        val expiry = Instant.parse(quote.text("deadline")).epochSecond
        val created = order.getLong("createdAtEpochSeconds")
        return (quote.opt("paymentDeadline") as? String)?.let {
            Instant.parse(it).epochSecond.also { end ->
                check(end <= expiry && end in created..created + 900 && (order.text("mode") != "preview" || end == expiry))
            }
        } ?: minOf(expiry, created + 600)
    }

    fun verify(order: JSONObject, wanted: JSONObject, catalog: NearCatalog, live: Boolean = false) {
        verifyWithManager(order, wanted, catalog, live, manager)
    }

    private fun verifyWithManager(
        order: JSONObject, wanted: JSONObject, catalog: NearCatalog, live: Boolean, manager: ByteArray,
    ) {
        val request = order.getJSONObject("request")
        check(request.isNull("checkout")) { "Complete this website payment in the extension." }
        val keys = listOf("version","identityVersion","ledger","operationId","accountId","publicKey","kind","mode",
            "originAssetId","destinationAssetId","amountAtomic","recipientAddress","refundAddress","slippageBps")
        check(keys.all { request.get(it) == wanted.get(it) })
        check(request.keys().asSequence().all { it in keys || it == "checkout" && request.isNull(it) })
        check(listOf("version","identityVersion","ledger","operationId","accountId","kind","mode").all { order.get(it) == request.get(it) })
        val kind = request.text("kind")
        val mode = request.text("mode")
        val account = request.text("accountId")
        check(request.getInt("version") == 1 && request.getInt("identityVersion") == 2 && request.text("ledger") == "confidential")
        check(kind in setOf("pay", "fund") && mode in setOf("preview", "execution") && gatewayId(request.text("operationId")))
        val source = request.text("originAssetId")
        val destination = request.text("destinationAssetId")
        val recipient = request.text("recipientAddress")
        val internal = kind == "pay" && recipient == account && destination == GatewayOperations.ZEC
        check(amount(request.text("amountAtomic"), true) && request.getInt("slippageBps") == 100 && recipient.length <= 512)
        check(account == request.text("refundAddress") && (kind != "fund" || recipient == account && source == GatewayOperations.ZEC))
        check(kind != "pay" || internal || externalDestination(destination))
        val state = order.text("state")
        val evidence = order.getJSONObject("evidence")
        check(state in setOf("QUOTE_PENDING","QUOTED","AWAITING_DEPOSIT","PREPARED","SUBMITTED","PROCESSING","COMPLETE","REFUNDED","FAILED","RECOVERY_REQUIRED","CANCELLED","EXPIRED"))
        val created = order.getLong("createdAtEpochSeconds")
        check(created in 0..gatewayNow()+30 && order.getLong("updatedAtEpochSeconds") >= created)
        if (order.isNull("quote")) {
            check(!live && state in setOf("QUOTE_PENDING","FAILED","CANCELLED","EXPIRED") && order.isNull("authorization"))
            return
        }
        val q = order.getJSONObject("quote")
        catalog.checkAsset(q.getJSONObject("originAsset"), source)
        catalog.checkAsset(q.getJSONObject("destinationAsset"), destination)
        check(amount(q.text("amountOutAtomic"), true) && amount(q.text("minimumAmountOutAtomic"), true)
            && q.text("minimumAmountOutAtomic").toBigInteger() <= q.text("amountOutAtomic").toBigInteger())
        check(q.text("amountInAtomic") == request.text("amountAtomic") && q.isNull("appFeeBps") && q.getInt("providerFeeBps") in 0..10_000)
        val text = q.getString("providerSignedQuoteJson")
        require(text.toByteArray().size <= 32768)
        val signature = decode(q.text("providerSignature").removePrefix("ed25519:"))
        check(signature.size == 64 && GatewayKeys.verify(manager, encode(MessageDigest.getInstance("SHA-256").digest(text.toByteArray())).toByteArray(), signature))
        val signed = JSONObject(text)
        fun signedAsset(field: String) = signed.text(field).let { aliases[it] ?: it }
        check(signedAsset("originAsset") == source && signedAsset("destinationAsset") == destination &&
            signed.text("amount") == request.text("amountAtomic") && signed.text("amountIn") == q.text("amountInAtomic") &&
            signed.text("amountOut") == q.text("amountOutAtomic") && signed.text("minAmountOut") == q.text("minimumAmountOutAtomic") &&
            signed.text("recipient") == recipient && signed.text("refundTo") == account && signed.text("refundType") == "CONFIDENTIAL_INTENTS" &&
            signed.text("depositType") == (if (kind == "fund") "ORIGIN_CHAIN" else "CONFIDENTIAL_INTENTS") &&
            signed.text("recipientType") == (if (kind == "fund" || internal) "CONFIDENTIAL_INTENTS" else "DESTINATION_CHAIN") &&
            signed.text("swapType") == "EXACT_INPUT" && signed.getInt("slippageTolerance") == request.getInt("slippageBps") &&
            signed.getBoolean("dry") == (mode == "preview") && signed.text("deadline") == q.text("deadline"))
        if (mode == "preview") check(q.isNull("depositAddress") && q.isNull("depositMemo"))
        else check(signed.text("depositAddress") == q.text("depositAddress") && (signed.opt("depositMemo") as? String) == (q.opt("depositMemo") as? String))
        val end = cutoff(order)
        if (live) check(end > gatewayNow()) { "This quote expired. Review a new payment." }
        if (state == "COMPLETE" || state == "REFUNDED") {
            val status = if (state == "COMPLETE") "SUCCESS" else "REFUNDED"
            check(evidence.text("providerStatus") == status && evidence.getBoolean("safeToRetry"))
            if (kind == "fund" || internal || state == "REFUNDED") {
                val c = evidence.getJSONObject("confirmation")
                val received = c.text("amountAtomic")
                check(c.text("kind") == "provider_confirmed_private" && c.text("status") == status && c.text("accountId") == account &&
                    c.text("assetId") == (if (state == "REFUNDED") source else destination) && amount(received, true) &&
                    c.getLong("observedAtEpochSeconds") in 1..gatewayNow()+30)
                check(if (state == "REFUNDED") received.toBigInteger() <= q.text("amountInAtomic").toBigInteger() else received.toBigInteger() >= q.text("minimumAmountOutAtomic").toBigInteger())
            } else {
                val txs = evidence.getJSONArray("destinationTransactionHashes")
                check(txs.length() in 1..32 && (0 until txs.length()).all { txs.getString(it).length in 1..256 })
            }
        }
    }
}
