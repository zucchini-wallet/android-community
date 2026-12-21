package xyz.zucchinifi.wallet

import java.math.BigDecimal
import java.time.Instant
import java.util.Base64
import org.json.JSONArray
import org.json.JSONObject

internal data class GatewayAsset(val id: String, val symbol: String, val chain: String, val decimals: Int, val price: BigDecimal?) {
    val label: String get() = "$symbol · " + (mapOf("zec" to "Zcash", "sol" to "Solana", "eth" to "Ethereum", "btc" to "Bitcoin")[chain] ?: chain.replaceFirstChar { it.uppercase() })
    fun format(atomic: String): String = atomic.toBigDecimal().movePointLeft(decimals).stripTrailingZeros().toPlainString()
}

internal data class GatewayRail(val id: String, val title: String, val atomic: String, val expires: Long) {
    val estimate: String get() = atomic.toBigDecimal().movePointLeft(6).stripTrailingZeros().toPlainString()
}

internal sealed interface BuyOptions {
    data class Quotes(val rails: List<GatewayRail>, val listedMethods: List<String>) : BuyOptions
    data class Marketplace(val methods: List<String>) : BuyOptions
}

internal data class SwapDraft(val source: GatewayAsset, val destination: GatewayAsset, val amount: String, val recipient: String, val refund: String) {
    fun body(mode: String) = gatewayJson("amountAtomic" to amount, "originAssetId" to source.id, "destinationAssetId" to destination.id,
        "recipientAddress" to recipient, "refundAddress" to refund, "mode" to mode, "slippageBps" to 100)
}

internal class GatewayOperations(val gateway: GatewayClient, val session: String, val network: String) {
    fun native(method: String, vararg fields: Pair<String, Any>): JSONObject =
        NativeBridge.call(method, gatewayJson("sessionId" to session, *fields))

    fun data(key: String): String? {
        val result = native("readAppData", "key" to key)
        return result.opt("value") as? String
    }

    fun save(key: String, value: String) {
        native("writeAppData", "key" to key, "value" to value)
        check(data(key) == value) { "Could not verify the saved record." }
    }

    fun assets(privateCatalog: Boolean = false): List<GatewayAsset> {
        check(network == "mainnet")
        val response = gateway.request(if (privateCatalog) "intents/private/assets" else "swaps/assets")
        check(response.text("provider") == "near_one_click")
        val assets = response.objects("assets", if (privateCatalog) 512 else 128).map {
            val id = it.text("assetId")
            val symbol = it.text("symbol")
            val chain = it.text("blockchain")
            val decimals = it.getInt("decimals")
            val price = (it.opt("priceUsd") as? String)?.toBigDecimalOrNull()?.takeIf { price -> price.signum() > 0 }
            check(id.length <= 512 && symbol.length <= 32 && chain.length <= 64 && decimals in 0..255)
            GatewayAsset(id, symbol, chain, decimals, price)
        }
        check(assets.distinctBy { it.id }.size == assets.size)
        return assets
    }

    fun preview(draft: SwapDraft): JSONObject {
        check(network == "mainnet")
        val result = gateway.request("swaps/quotes", draft.body("preview"))
        verifyQuote(result, draft, "preview")
        return result
    }

    fun createSwap(draft: SwapDraft, preview: JSONObject, obtained: Long): JSONObject = synchronized(recordLock) {
        check(network == "mainnet")
        verifyQuote(preview, draft, "preview")
        check(gatewayNow() in obtained until obtained + 60) { "Refresh the quote before continuing." }
        val orders = history().toMutableList()
        if (orders.size >= 32) {
            val terminal = orders.indexOfLast { it.optString("state") in terminalStates }
            check(terminal >= 0) { "Resolve a previous swap before creating another." }
            orders.removeAt(terminal)
        }
        val result = gateway.request("swaps/quotes", draft.body("execution"))
        verifyQuote(result, draft, "execution")
        val quote = result.getJSONObject("quote")
        val deposit = quote.getJSONObject("deposit")
        val expiry = listOf("deadline", "inactiveAt").mapNotNull { key ->
            (deposit.opt(key) as? String)?.let { Instant.parse(it).epochSecond }
        }.minOrNull() ?: error("The deposit time could not be verified.")
        check(expiry > gatewayNow()) { "This quote expired. Request another." }
        val record = gatewayJson("id" to result.text("orderId"), "providerQuoteId" to result.text("providerQuoteId"),
            "state" to "PENDING_DEPOSIT", "expiry" to expiry, "deposit" to deposit.text("address"),
            "source" to draft.source.label, "sourceId" to draft.source.id, "sourceChain" to draft.source.chain, "destination" to draft.destination.label,
            "input" to draft.source.format(draft.amount), "output" to draft.destination.format(quote.text("amountOutAtomic")),
            "minimum" to draft.destination.format(quote.text("minimumAmountOutAtomic")),
            "recipient" to draft.recipient, "refund" to draft.refund, "createdAt" to gatewayNow())
        if (!result.isNull("appFeeBps")) record.put("appFeeBps", result.getInt("appFeeBps"))
        (deposit.opt("memo") as? String)?.let { record.put("memo", it) }
        orders.add(0, record)
        writeOrders(orders)
        record
    }

    fun history(): List<JSONObject> {
        val encoded = data("swap-orders-v1") ?: return emptyList()
        val values = JSONArray(encoded)
        check(values.length() <= 32)
        return List(values.length()) { values.getJSONObject(it) }
    }

    private fun writeOrders(orders: List<JSONObject>) = save("swap-orders-v1", JSONArray(orders).toString())

    fun refreshSwap(id: String): JSONObject = synchronized(recordLock) {
        val orders = history()
        val record = orders.single { it.text("id") == id }
        val submission = native("status").optJSONObject("swapSubmissions")?.optJSONObject(id)
        if (submission != null) {
            val txid = submission.text("txid")
            check(txid.matches(Regex("[a-fA-F0-9]{64}")))
            record.put("walletSubmission", submission.text("status")).put("txid", txid)
            writeOrders(orders)
            if (submission.text("status") == "submitted" && !record.optBoolean("reported")) {
                val notified = gateway.request("swaps/deposits", gatewayJson("orderId" to id, "transactionHash" to txid))
                check(notified.getBoolean("accepted"))
                record.put("reported", true)
                writeOrders(orders)
            }
        }
        val status = gateway.request("swaps/status", gatewayJson("orderId" to id))
        check(status.text("provider") == "near_one_click" && status.text("orderId") == id &&
            status.text("providerQuoteId") == record.text("providerQuoteId") &&
            status.text("trackingSource") in setOf("one_click_status", "explorer_reconciliation"))
        val state = status.text("status")
        check(state in terminalStates || state in setOf("INCOMPLETE_DEPOSIT", "PENDING_DEPOSIT", "KNOWN_DEPOSIT_TX", "PROCESSING"))
        val asOf = Instant.parse(status.text("updatedAt")).toEpochMilli()
        check(asOf >= record.optLong("statusAsOf") && (record.optString("state") !in terminalStates || state == record.optString("state")))
        val detected = status.objects("originTransactions", 32).isNotEmpty() ||
            status.objects("destinationTransactions", 32).isNotEmpty() ||
            (status.optJSONObject("amounts")?.opt("depositedAmountAtomic") as? String)?.let { it != "0" } == true
        if (detected) record.put("depositDetected", true)
        if (state != "PENDING_DEPOSIT" || detected) record.remove("archived")
        record.put("state", state).put("statusAsOf", asOf)
        writeOrders(orders)
        record
    }

    fun archive(id: String): Unit = synchronized(recordLock) {
        val verified = refreshSwap(id)
        check(verified.text("state") == "PENDING_DEPOSIT" && verified.isNull("walletSubmission") &&
            verified.isNull("txid") && !verified.optBoolean("depositDetected")) { "A swap with payment activity must stay in history." }
        val saved = history()
        saved.single { it.text("id") == id }.put("archived", true)
        writeOrders(saved)
    }

    fun restoreSwap(id: String): Unit = synchronized(recordLock) {
        val orders = history()
        orders.single { it.text("id") == id }.remove("archived")
        writeOrders(orders)
    }

    fun track(id: String, hash: String): JSONObject = synchronized(recordLock) {
        val stored = history()
        val record = stored.single { it.text("id") == id }
        check(record.text("state") !in terminalStates)
        val chain = record.text("sourceChain")
        require(validTransactionId(chain, hash)) { "Enter a valid transaction ID for the sending network." }
        val previous = record.opt("txid") as? String
        check(previous == null || previous == hash) { "This order already has a different deposit transaction." }
        val response = gateway.request("swaps/deposits", gatewayJson("orderId" to id, "transactionHash" to hash))
        check(response.getBoolean("accepted"))
        record.put("txid", hash).put("reported", true).remove("archived")
        writeOrders(stored)
        refreshSwap(id)
    }

    private fun checkedDeposit(id: String): JSONObject {
        val record = refreshSwap(id)
        check(record.text("sourceId") == ZEC && network == "mainnet" && record.text("state") == "PENDING_DEPOSIT" && !record.optBoolean("archived") && record.isNull("walletSubmission") && record.isNull("txid") && !record.optBoolean("depositDetected")) {
            "Check this swap’s history before making a deposit."
        }
        val expiry = record.getLong("expiry")
        check(expiry > gatewayNow()) { "This deposit has expired." }
        return record
    }

    fun reviewDeposit(id: String): JSONObject {
        val record = checkedDeposit(id)
        val expiry = record.getLong("expiry")
        val recipient = record.text("deposit")
        val atomic = toAtomic(record.text("input"), 8).toLong()
        val review = native("propose", "recipient" to recipient, "amountZatoshis" to atomic,
            "memo" to record.optString("memo", ""), "allowTransparent" to true,
            "contextOrderId" to id, "contextExpiresAt" to expiry, "contextKind" to "swap_deposit")
        check(review.text("recipient") == recipient && review.getLong("amountZatoshis") == atomic &&
            review.getLong("feeZatoshis") >= 0 && review.getLong("expiresAt") > gatewayNow() && review.text("proposalId").isNotBlank())
        return review
    }

    fun submitDeposit(review: JSONObject, orderId: String): JSONObject = synchronized(recordLock) {
        // Reconcile activity that arrived during review or the device authentication prompt.
        val record = checkedDeposit(orderId)
        check(review.text("recipient") == record.text("deposit") &&
            review.getLong("amountZatoshis") == toAtomic(record.text("input"), 8).toLong() &&
            review.getLong("expiresAt") > gatewayNow()) { "Refresh the deposit review." }
        // The native engine rechecks the context and journals the signed transaction before broadcasting.
        val submitted = native("submit", "proposalId" to review.text("proposalId"))
        check(submitted.text("status") == "submitted" && submitted.text("txid").matches(Regex("[a-fA-F0-9]{64}"))) {
            "Open swap history to recover the deposit."
        }
        refreshSwap(orderId)
    }

    fun buyOptions(baseAddress: String, fiat: String, currency: String): BuyOptions {
        check(network == "mainnet" && baseAddress.matches(Regex("0x[0-9a-fA-F]{40}")))
        require(fiat.matches(Regex("[1-9][0-9]{0,5}"))) { "Enter a whole amount from 1 to 999999." }
        require(currency in setOf("USD", "EUR", "GBP"))
        val amount = "$fiat.00"
        val result = gateway.request("buys/availability", gatewayJson("baseRecipientAddress" to baseAddress, "fiatAmount" to amount, "fiatCurrency" to currency))
        return GatewayPurchases.checkAvailability(result, amount, currency)
    }

    fun resolveX(input: String, userId: String): String {
        val name = input.trim().removePrefix("@").lowercase()
        require(name.matches(Regex("[a-z0-9_]{1,15}")) && userId.matches(Regex("[0-9]{1,20}"))) { "Enter the X handle and numeric account ID." }
        val result = gateway.request("registry/x/resolve", gatewayJson("handle" to name, "userId" to userId, "network" to network))
        if (result.text("status") == "not_registered") {
            check(result.text("handle") == name && result.text("network") == network)
            error("This account has not registered an address.")
        }
        val binding = result.getJSONObject("binding")
        check(result.text("status") == "registered" && result.text("verification") == "x_oauth_registry" && result.getLong("expiresAt") > gatewayNow())
        check(result.text("resolutionId").matches(hashId) && binding.text("userId") == userId && binding.text("handle") == name &&
            binding.text("network") == network && !binding.getBoolean("revoked") && binding.getLong("version") > 0)
        return binding.text("address").also { check(isUnified(it, network)) }
    }

    fun resolveName(input: String): String {
        val name = input.trim().lowercase().removeSuffix(".zcash") + ".zcash"
        require(name.matches(Regex("[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?\\.zcash"))) { "Enter a valid Zcash name." }
        val info = native("status")
        val minimumHeight = info.optLong("syncedHeight", 0)
        val result = gateway.request("tips/resolve", gatewayJson("provider" to "zns", "identity" to name,
            "network" to network, "minimumIndexerHeight" to minimumHeight))
        check(result.text("provider") == "zns" && result.text("identity") == name && result.text("network") == network &&
            result.getBoolean("signatureVerified") && result.text("resolutionId").matches(hashId) && result.getLong("expiresAt") > gatewayNow())
        val evidence = result.getJSONObject("evidence")
        val height = evidence.getLong("indexerHeight")
        check(height >= minimumHeight && evidence.getLong("registrationHeight") in 1..height && evidence.text("transactionId").matches(Regex("[0-9a-fA-F]{64}")))
        val address = result.text("address")
        val action = evidence.text("lastAction")
        check(action in setOf("BUY", "CLAIM", "UPDATE") && address.length <= 256)
        val prefix = "$action:${name.removeSuffix(".zcash")}:$address"
        val signed = evidence.text("signedPayload")
        check(if (action == "UPDATE") signed.matches(Regex(Regex.escape(prefix) + ":(0|[1-9][0-9]*)")) else signed == prefix)
        val key = evidence.text("publicKey")
        check(when (evidence.text("signer")) { "pinned_admin" -> key == "zobrGyAwpM3mtC0Vo4UOk0bc9Ygg0gdDeD8dCQAOXI4="; "sovereign_owner" -> true; else -> false })
        check(GatewayKeys.verify(Base64.getDecoder().decode(key), signed.toByteArray(), Base64.getDecoder().decode(evidence.text("signature"))))
        return address
    }

    companion object {
        private val recordLock = Any()
        val terminalStates = setOf("SUCCESS", "REFUNDED", "FAILED")
        val hashId = Regex("[A-Za-z0-9_-]{43}")
        val amountPattern = Regex("0|[1-9][0-9]{0,77}")
        const val ZEC = "nep141:zec.omft.near"
        fun isUnified(address: String, network: String) = address.length <= 2048 && address.startsWith(if (network == "mainnet") "u1" else "utest1")
        fun validTransactionId(chain: String, hash: String): Boolean = when(chain) {
            "zec", "btc", "ltc", "bch", "doge" -> hash.matches(Regex("[a-fA-F0-9]{64}"))
            "base", "eth", "op", "arb", "pol", "bsc", "avax" -> hash.matches(Regex("0x[a-fA-F0-9]{64}"))
            "sol" -> {
                val alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
                if (hash.length !in 64..88 || hash.any { it !in alphabet }) false else {
                    val decoded = hash.fold(java.math.BigInteger.ZERO) { n, c ->
                        n * java.math.BigInteger.valueOf(58) + java.math.BigInteger.valueOf(alphabet.indexOf(c).toLong())
                    }
                    (decoded.bitLength() + 7) / 8 + hash.takeWhile { it == '1' }.length == 64
                }
            }
            else -> false
        }
        fun toAtomic(input: String, decimals: Int): String {
            require(input.length in 1..160 && input.matches(Regex("(0|[1-9][0-9]*)(\\.[0-9]+)?"))) { "Enter a valid amount." }
            val decimal = input.toBigDecimal()
            require(decimal.scale() <= decimals) { "This asset supports up to $decimals decimal places." }
            val atomic = decimal.movePointRight(decimals).toBigIntegerExact().toString()
            require(atomic != "0" && atomic.matches(amountPattern)) { "Enter a positive amount." }
            return atomic
        }
        fun verifyQuote(value: JSONObject, draft: SwapDraft, mode: String) {
            val q = value.getJSONObject("quote")
            check(value.text("provider") == "near_one_click" && value.text("integrity") == "provider_signature_verified" &&
                value.text("originAsset") == draft.source.id && value.text("destinationAsset") == draft.destination.id &&
                value.text("mode") == mode && q.text("amountInAtomic") == draft.amount)
            check(value.text("providerQuoteId").length <= 512 && value.text("providerSignature").length <= 2048)
            if (!value.isNull("appFeeBps")) check(value.get("appFeeBps") is Int && value.getInt("appFeeBps") in 0..100)
            for (field in listOf("withdrawFeeAtomic", "refundFeeAtomic")) {
                if (!q.isNull(field)) check(q.text(field).matches(amountPattern))
            }
            val output = q.text("amountOutAtomic")
            val minimum = q.text("minimumAmountOutAtomic")
            check(output.matches(amountPattern) && minimum.matches(amountPattern) && minimum != "0" && minimum.toBigInteger() <= output.toBigInteger())
            if (mode == "preview") check(value.isNull("orderId") && q.isNull("deposit"))
            else check(gatewayId(value.text("orderId")) && q.getJSONObject("deposit").text("address").length <= 2048)
        }
    }
}
