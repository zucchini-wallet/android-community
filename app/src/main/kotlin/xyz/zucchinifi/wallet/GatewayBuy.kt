package xyz.zucchinifi.wallet

import org.json.JSONArray
import org.json.JSONObject

internal class GatewayPurchases(val ops: GatewayOperations, private val base: String) {
    private val gateway = ops.gateway
    fun history(): List<JSONObject> {
        val array = JSONArray(ops.data("buy-orders-v1") ?: "[]")
        check(array.length() <= 32)
        val rows = List(array.length()) { array.getJSONObject(it) }
        check(rows.distinctBy { it.text("buyOrderId") }.size == rows.size)
        rows.forEach { validateOrder(it) }
        return rows
    }

    fun persist(order: JSONObject) = synchronized(lock) {
        validateOrder(order)
        val prior = history()
        require(order.toString().length < 65536)
        val rows = listOf(order) + prior.filter { it.text("buyOrderId") != order.text("buyOrderId") }
        check(rows.size <= 32)
        ops.save("buy-orders-v1", JSONArray(rows).toString())
    }

    fun preview(amount: String, currency: String, rail: GatewayRail): JSONObject = synchronized(lock) {
        check(ops.network == "mainnet" && base.matches(Regex("0x[0-9a-fA-F]{40}")))
        require(amount.matches(Regex("[1-9][0-9]{0,5}")) && currency in currencies && rail.id in rails)
        check(rail.expires > gatewayNow()) { "Refresh payment options to get a current quote." }
        val rows = history()
        val existing = rows.firstOrNull {
            it.text("fiatAmount") == "$amount.00" && it.text("fiatCurrency") == currency && it.text("rail") == rail.id &&
                (it.text("state") == "DRAFT" || (it.text("state") == "QUOTED" && (it.optJSONObject("peerQuote")?.optLong("expiresAt") ?: 0L) > gatewayNow()))
        }
        val draft = existing ?: run {
            check(rows.size < 32) { "Discard an unused quote in purchase history before starting another." }
            val request = gatewayJson("baseRecipientAddress" to base, "fiatAmount" to "$amount.00", "fiatCurrency" to currency, "rail" to rail.id)
            val fresh = gateway.request("buys/orders", request)
            check(!fresh.has("_local") && fresh.isNull("peerIntentHash") && fresh.isNull("swapOrderId") && fresh.isNull("recovery"))
            validateOrder(fresh)
            check(fresh.text("state") == "DRAFT" && fresh.text("rail") == rail.id &&
                fresh.text("fiatCurrency") == currency && fresh.text("fiatAmount") == "$amount.00")
            persist(fresh)
            fresh
        }
        requestQuote(draft)
    }

    fun requestQuote(draft: JSONObject): JSONObject = synchronized(lock) {
        val original = refresh(draft.text("buyOrderId"))
        if (original.text("state") != "DRAFT") return@synchronized original
        val quote = gateway.request("buys/quotes", gatewayJson("buyOrderId" to original.text("buyOrderId")))
        for (key in listOf("buyOrderId","rail","fiatCurrency","fiatAmount")) check(quote.text(key) == original.text(key))
        verifyPeerQuote(quote.getJSONObject("quote"), original.text("rail"), live = true)
        readStatus(original.text("buyOrderId"), quote.getJSONObject("quote"))
    }

    fun refresh(id: String): JSONObject = synchronized(lock) { readStatus(id, null) }

    private fun readStatus(id: String, expectedQuote: JSONObject?): JSONObject {
        val old = history().single { it.text("buyOrderId") == id }
        val current = gateway.request("buys/status", gatewayJson("buyOrderId" to id))
        validateOrder(current)
        bindRefreshedOrder(old, current)
        if (expectedQuote != null) check(sameBuyJson(current.opt("peerQuote"), expectedQuote))
        val reservation = old.optJSONObject("_local")?.optJSONObject("reservation")
        if (reservation != null && !reservation.isNull("intentHash") && !current.isNull("peerIntentHash")) {
            check(reservation.text("intentHash").equals(current.text("peerIntentHash"), true))
        }
        persist(current)
        return current
    }

    /** Retry an existing reservation/cancellation transaction. Creating a new reservation
     * requires a verified provider checkout and proof handoff, unavailable in this build. */
    fun reconcileReservation(id: String): JSONObject = synchronized(lock) {
        val order = refresh(id)
        if (order.text("state") != "INTENT_SIGNALING") return@synchronized order
        val result = BuyEvidence.reservation(gateway.request("buys/intents/sponsor", gatewayJson("buyOrderId" to id)))
        saveEvidence(order, "reservation", result)
        refresh(id)
    }

    fun cancelUnpaid(id: String): JSONObject = synchronized(lock) {
        val order = refresh(id)
        val state = order.text("state")
        if (state == "CANCELLED") return@synchronized order
        check(state in setOf("AWAITING_FIAT", "CANCEL_PENDING") && !order.isNull("peerIntentHash"))
        // Persist the user's decision before sending the first request. A timeout can
        // only resume this cancellation; it must never lead back to payment instructions.
        val local = order.optJSONObject("_local") ?: JSONObject().also { order.put("_local", it) }
        local.put("cancelRequested", true)
        persist(order)
        val result = BuyEvidence.cancellation(gateway.request("buys/intents/cancel", gatewayJson("buyOrderId" to id)))
        saveEvidence(order, "cancellation", result)
        refresh(id)
    }

    private fun saveEvidence(order: JSONObject, key: String, result: JSONObject) {
        val local = order.optJSONObject("_local") ?: JSONObject().also { order.put("_local", it) }
        val previous = local.optJSONObject(key)
        check(previous == null || previous.text("transactionHash").equals(result.text("transactionHash"), true))
        local.put(key, result)
        persist(order)
    }

    fun discard(id: String) = synchronized(lock) {
        val current = refresh(id)
        check(canDiscard(current))
        ops.save("buy-orders-v1", JSONArray(history().filter { it.text("buyOrderId") != id }).toString())
    }

    private fun validateOrder(order: JSONObject) {
        check(gatewayId(order.text("buyOrderId")) && order.text("baseRecipientAddress").equals(base, true))
        check(order.text("fiatCurrency") in currencies && order.text("rail") in rails && order.text("fiatAmount").matches(Regex("[1-9][0-9]{0,5}\\.00")))
        check(order.getLong("createdAt") > 0 && order.getLong("updatedAt") >= order.getLong("createdAt") &&
            order.text("state") in setOf("DRAFT","QUOTED","EXPIRED","CANCELLED","FAILED","CANCEL_PENDING","AWAITING_FIAT","ATTESTING",
                "INTENT_SIGNALING","BASE_USDC_RECEIVED","BASE_RECOVERY","CONVERTING_TO_ZEC","SHIELDING","COMPLETE"))
        check(order.isNull("peerIntentHash") || order.text("peerIntentHash").matches(Regex("0x[0-9A-Fa-f]{64}")))
        check(order.isNull("swapOrderId") || gatewayId(order.text("swapOrderId")))
        if (order.text("state") in setOf("AWAITING_FIAT", "ATTESTING", "CANCEL_PENDING", "BASE_USDC_RECEIVED", "CONVERTING_TO_ZEC", "SHIELDING", "COMPLETE")) {
            check(!order.isNull("peerIntentHash") && !order.isNull("peerQuote"))
        }
        val fee = order.getJSONObject("serviceFeeTerms")
        check(fee.getInt("version") == 1 && fee.text("treasury").equals(treasury, true) && fee.text("amountMicrounits") == "1000000" &&
            !fee.getBoolean("refundable") && fee.getBoolean("additionalToPeerReferral"))
        order.optJSONObject("peerQuote")?.let { verifyPeerQuote(it, order.text("rail"), false) }
    }

    companion object {
        val currencies = setOf("USD", "EUR", "GBP")
        val rails = setOf("cashapp","venmo","wise","revolut")
        private val lock = Any()
        private const val treasury = "0xfb830ecd5e076848da900c6775067453e21cdbb3"
        fun title(id: String): String = when (id) {
            "cashapp" -> "Cash App"
            "venmo" -> "Venmo"
            "wise" -> "Wise"
            "revolut" -> "Revolut"
            else -> error("Unknown payment method.")
        }

        fun checkAvailability(result: JSONObject, amount: String, currency: String): BuyOptions {
            check(result.text("fiatAmount") == amount && result.text("fiatCurrency") == currency && result.getLong("checkedAt") > 0)
            val rows = result.objects("rails", 4)
            check(rows.size == 4 && rows.map { it.text("rail") }.toSet() == rails)
            val quotes = mutableListOf<GatewayRail>()
            val listings = mutableListOf<String>()
            for (row in rows) {
                val id = row.text("rail")
                val listed = row.getBoolean("marketplaceAvailable") && row.getBoolean("supported")
                if (row.getBoolean("available")) {
                    val atomic = row.text("estimatedUsdcAmountAtomic")
                    val expires = row.getLong("expiresAt")
                    check(listed && atomic.matches(GatewayOperations.amountPattern) && atomic != "0" && expires > gatewayNow())
                    quotes.add(GatewayRail(id, title(id), atomic, expires))
                } else {
                    check(row.isNull("estimatedUsdcAmountAtomic") && row.isNull("expiresAt"))
                    if (listed) listings.add(title(id))
                }
            }
            if (quotes.isEmpty()) {
                check(result.isNull("recommendedRail"))
                return BuyOptions.Marketplace(listings)
            }
            val best = quotes.single { it.id == result.text("recommendedRail") }
            check(quotes.all { it.atomic.toBigInteger() <= best.atomic.toBigInteger() })
            return BuyOptions.Quotes(listOf(best) + quotes.filterNot { it.id == best.id }, listings)
        }

        fun canDiscard(order: JSONObject) = order.text("state") in setOf("QUOTED","DRAFT","EXPIRED") &&
            order.isNull("peerIntentHash") && order.isNull("swapOrderId") && order.isNull("_local")

        fun bindRefreshedOrder(old: JSONObject, current: JSONObject) {
            check(!current.has("_local"))
            for (key in listOf("buyOrderId", "rail", "fiatAmount", "fiatCurrency")) check(current.text(key) == old.text(key))
            check(current.text("baseRecipientAddress").equals(old.text("baseRecipientAddress"), true))
            check(current.getLong("createdAt") == old.getLong("createdAt") && current.getLong("updatedAt") >= old.getLong("updatedAt"))
            check(sameBuyJson(old.opt("serviceFeeTerms"), current.opt("serviceFeeTerms")))
            check(old.isNull("peerQuote") || sameBuyJson(old.opt("peerQuote"), current.opt("peerQuote")))
            check(old.isNull("peerIntentHash") || current.text("peerIntentHash").equals(old.text("peerIntentHash"), true))
            val before = old.text("state")
            val after = current.text("state")
            check(before == after || before !in setOf("COMPLETE", "CANCELLED", "EXPIRED", "FAILED"))
            val fiatStates = setOf("QUOTED", "DRAFT", "INTENT_SIGNALING", "AWAITING_FIAT", "ATTESTING", "CANCEL_PENDING")
            check(before in fiatStates || after !in fiatStates)
            if (before == "CANCEL_PENDING") check(after in setOf("CANCEL_PENDING", "CANCELLED", "FAILED", "BASE_RECOVERY", "EXPIRED"))
            if (before == "ATTESTING") check(after !in setOf("INTENT_SIGNALING", "AWAITING_FIAT"))
            if (before == "AWAITING_FIAT") check(after != "INTENT_SIGNALING")
            check(before in setOf("DRAFT", "QUOTED") || after !in setOf("DRAFT", "QUOTED"))
            check(before != "QUOTED" || after != "DRAFT")
            old.optJSONObject("_local")?.let { current.put("_local", JSONObject(it.toString())) }
            if (!sameBuyJson(old.opt("recovery"), current.opt("recovery"))) {
                reconcileBuyRecovery(old, current)
            } else {
                check(old.isNull("swapOrderId") || old.text("swapOrderId") == current.text("swapOrderId"))
            }
        }

        fun verifyPeerQuote(quote: JSONObject, rail: String, live: Boolean) {
            check(quote.text("processorName") == rail && quote.getInt("usdcDecimals") == 6 &&
                quote.text("makerOffchainId").length <= 256 && quote.text("zkp2pFeeFormatted").length <= 64)
            val gross = quote.text("grossUsdcAmountAtomic")
            val net = quote.text("estimatedUsdcAmountAtomic")
            val fee = quote.text("referrerFeeAmountAtomic")
            check(listOf(gross, net, fee).all { it.matches(GatewayOperations.amountPattern) })
            check(gross != "0" && net.toBigInteger() <= gross.toBigInteger() && fee.toBigInteger() <= gross.toBigInteger())
            check(quote.getInt("referrerFeeBps") == 50 && quote.text("referrerFeeRecipient").equals(treasury, true))
            check(quote.getLong("expiresAt") > 0 && fee.toBigInteger() == gross.toBigInteger() / 200.toBigInteger())
            check(!live || quote.getLong("expiresAt") > gatewayNow()) { "This quote expired. Refresh the payment options." }
        }
    }
}

internal fun sameBuyJson(a: Any?, b: Any?): Boolean = when {
    (a == null || a === JSONObject.NULL) && (b == null || b === JSONObject.NULL) -> true
    a is JSONObject && b is JSONObject -> a.length() == b.length() && a.keys().asSequence().all {
        b.has(it) && sameBuyJson(a.opt(it), b.opt(it))
    }
    a is JSONArray && b is JSONArray -> a.length() == b.length() && (0 until a.length()).all { sameBuyJson(a.opt(it), b.opt(it)) }
    // Android's JSON parser chooses Int or Long by magnitude on each decoding.
    (a is Int || a is Long) && (b is Int || b is Long) -> (a as Number).toLong() == (b as Number).toLong()
    else -> a == b
}
