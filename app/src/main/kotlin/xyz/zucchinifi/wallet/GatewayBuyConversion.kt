package xyz.zucchinifi.wallet

import java.time.Instant
import org.json.JSONArray
import org.json.JSONObject

private const val baseUsdc = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913"
private const val adapter = "0xf4cda2d695112f74525a43080f91e9dca0cdc4f4"
private const val treasury = "0xfb830ecd5e076848da900c6775067453e21cdbb3"
private val usdcAsset = GatewayAsset("nep141:base-${baseUsdc}.omft.near", "USDC", "base", 6, null)
private val zecAsset = GatewayAsset(GatewayOperations.ZEC, "ZEC", "zec", 8, null)
private val addressPattern = Regex("0x[0-9a-fA-F]{40}")
private val hashPattern = Regex("0x[0-9a-fA-F]{64}")
private val signaturePattern = Regex("0x[0-9a-fA-F]{130}")

// Compact canonical identifiers and exact integer strings keep reviews independent of locale.
internal data class BuyAmounts(val total: String, val fee: String) {
    init {
        check(total.matches(Regex("[1-9][0-9]{0,19}")) && total.toULongOrNull() != null)
        check(fee in setOf("0", "1000000") && total.toBigInteger() > fee.toBigInteger())
    }
    val deposit get() = (total.toBigInteger() - fee.toBigInteger()).toString()
}

internal fun buyAmounts(order: JSONObject): BuyAmounts {
    val recovery = order.optJSONObject("recovery")
    val fee = order.getJSONObject("serviceFeeTerms")
    check(fee.getInt("version") == 1 && fee.text("treasury").equals(treasury, true) &&
        fee.text("amountMicrounits") == "1000000" && !fee.getBoolean("refundable") && fee.getBoolean("additionalToPeerReferral"))
    return BuyAmounts(recovery?.text("total") ?: order.getJSONObject("peerQuote").text("estimatedUsdcAmountAtomic"),
        recovery?.text("serviceFee") ?: fee.text("amountMicrounits"))
}

private fun JSONObject.integer(key: String): Long = when (val value = get(key)) {
    is Int -> value.toLong()
    is Long -> value
    else -> error("Invalid numeric settlement field.")
}

private fun JSONObject.optionalId(key: String): String? = if (isNull(key)) null else text(key)
private fun local(order: JSONObject): JSONObject = order.optJSONObject("_local") ?: JSONObject().also { order.put("_local", it) }

internal fun checkBuyPlan(order: JSONObject, conversion: JSONObject, plan: JSONObject) {
    val amounts = buyAmounts(order)
    val payer = order.text("baseRecipientAddress")
    check(plan.text("planId").let(::gatewayId) && plan.text("buyOrderId") == order.text("buyOrderId") &&
        plan.text("swapOrderId") == conversion.text("id") && plan.integer("chainId") == 8453L &&
        plan.text("payer").equals(payer, true) && plan.text("deposit").equals(conversion.text("deposit"), true) &&
        plan.text("adapter").equals(adapter, true) && plan.text("token").equals(baseUsdc, true) && plan.text("treasury").equals(treasury, true))
    val deposit = plan.text("deposit")
    check(deposit.matches(addressPattern) && listOf(payer, adapter, treasury, baseUsdc, "0x" + "0".repeat(40)).none { it.equals(deposit, true) })
    check(plan.text("total") == amounts.total && plan.text("serviceFee") == amounts.fee && conversion.text("amount") == amounts.deposit)
    val after = plan.integer("validAfter")
    val before = plan.integer("validBefore")
    check(after > 0 && before > after && before - after <= 601 && before < conversion.getLong("expiry"))
    check(listOf("salt", "nonce", "purchaseId", "conversionId").all { plan.text(it).matches(hashPattern) })
}

private fun samePlan(left: JSONObject, right: JSONObject) = sameBuyJson(left, right)

private fun checkResult(order: JSONObject, conversion: JSONObject, result: JSONObject, previous: JSONObject? = null) {
    val plan = result.getJSONObject("plan")
    checkBuyPlan(order, conversion, plan)
    val state = result.text("status")
    val hash = result.optionalId("transactionHash")
    check(state in setOf("review", "submitted", "confirmed", "reverted", "expired", "replaced") &&
        (hash == null || hash.matches(hashPattern)) && (state !in setOf("submitted", "confirmed", "reverted") || hash != null))
    if (previous != null) {
        check(samePlan(plan, previous.getJSONObject("plan")))
        if (previous.text("status") in setOf("confirmed","reverted")) check(state == previous.text("status") && hash == previous.optionalId("transactionHash"))
        if (previous.text("status") == "submitted") check(state != "review")
    }
}

// Status polling also uses this path when the application was interrupted immediately after recovery.
internal fun reconcileBuyRecovery(previous: JSONObject, incoming: JSONObject) {
    val saved = local(incoming)
    val conversion = saved.getJSONObject("conversion")
    val settlement = saved.getJSONObject("settlement")
    val plan = settlement.getJSONObject("result").getJSONObject("plan")
    checkBuyPlan(previous, conversion, plan)
    check(settlement.text("signature").matches(signaturePattern))
    val old = previous.optJSONObject("recovery")
    fun ids(r: JSONObject?): List<String> {
        if (r == null) return emptyList()
        val arr = r.getJSONArray("retiredSwapOrderIds")
        check(arr.length() in 1..16)
        return List(arr.length()) { arr.getString(it) }.also { check(it.all(::gatewayId) && it.distinct().size == it.size) }
    }
    val next = incoming.getJSONObject("recovery")
    check(incoming.text("state") == "BASE_USDC_RECEIVED" && incoming.isNull("swapOrderId") &&
        gatewayId(next.text("recoveryId")) && ids(next) == ids(old) + conversion.text("id") &&
        next.getLong("finalizedBlock") > 0 && next.getLong("finalizedBlock") >= (old?.getLong("finalizedBlock") ?: 0))
    val was = buyAmounts(previous)
    val now = buyAmounts(incoming)
    val evidence = next.text("evidenceKey")
    if (evidence.startsWith("expiry:")) {
        check(evidence.equals("expiry:${plan.text("payer")}:${plan.text("nonce")}", ignoreCase = true) && now == was)
    } else {
        check(evidence.matches(Regex("refund:0x[0-9a-f]{64}:[0-9]{1,8}")) && now.fee == "0" &&
            now.total.toBigInteger() <= was.deposit.toBigInteger())
    }
    val retired = saved.optJSONArray("retired") ?: JSONArray().also { saved.put("retired", it) }
    check(retired.length() < 16)
    retired.put(gatewayJson("conversion" to conversion, "settlement" to settlement))
    saved.remove("conversion")
    saved.remove("settlement")
}

internal class BuyConversion(private val access: BuyConversionAccess, private val transparent: String, private val id: String) {
    constructor(purchases: GatewayPurchases, transparent: String, id: String) :
        this(WalletBuyConversionAccess(purchases, id), transparent, id)

    private fun current() = access.current()
    private fun save(order: JSONObject): JSONObject = order.also(access::save)

    fun quote(): JSONObject {
        val order = current()
        val saved = local(order)
        check(order.text("state") == "BASE_USDC_RECEIVED" && order.isNull("swapOrderId"))
        val previous = saved.optJSONObject("settlement")
        if (previous != null) {
            val plan = previous.getJSONObject("result").getJSONObject("plan")
            check(previous.isNull("signature") && signed(plan) == null && previous.getJSONObject("result").text("status") in setOf("review", "expired") && previous.getJSONObject("result").isNull("transactionHash"))
        }
        val active = saved.optJSONObject("conversion")
        if (active != null && active.getLong("expiry") > gatewayNow() && previous == null) return order
        check(transparent.matches(Regex("t[13][1-9A-HJ-NP-Za-km-z]{33}")))
        val amount = buyAmounts(order).deposit
        val draft = SwapDraft(usdcAsset, zecAsset, amount, transparent, order.text("baseRecipientAddress"))
        val result = access.request("swaps/quotes", draft.body("execution"))
        GatewayOperations.verifyQuote(result, draft, "execution")
        val quote = result.getJSONObject("quote")
        val deposit = quote.getJSONObject("deposit")
        val expiry = listOf("deadline", "inactiveAt").mapNotNull { deposit.optionalId(it)?.let { raw -> Instant.parse(raw).epochSecond } }.minOrNull()
        check(expiry != null && expiry > gatewayNow() && deposit.text("address").matches(addressPattern) && deposit.isNull("memo"))
        saved.put("conversion", gatewayJson("id" to result.text("orderId"), "amount" to amount, "recipient" to transparent,
            "deposit" to deposit.text("address"), "expiry" to expiry, "minimum" to quote.text("minimumAmountOutAtomic")))
        saved.remove("settlement")
        return save(order)
    }

    private fun signed(plan: JSONObject): String? {
        val id = plan.text("planId")
        val result = access.native("readBuySettlementAuthorization", "proposalId" to id)
        if (result.isNull("authorization")) return null
        val auth = result.getJSONObject("authorization")
        check(auth.text("planId") == id)
        return auth.text("signature").also { check(it.matches(signaturePattern)) }
    }

    fun review(): JSONObject {
        val order = current()
        val saved = local(order)
        val c = saved.getJSONObject("conversion")
        check(order.text("state") == "BASE_USDC_RECEIVED" && order.isNull("swapOrderId") && saved.isNull("settlement") &&
            c.text("recipient") == transparent && c.getLong("expiry") > gatewayNow())
        val result = access.request("buys/settlement/prepare", gatewayJson("buyOrderId" to id, "swapOrderId" to c.text("id")))
        checkResult(order, c, result)
        check(result.text("status") == "review" && result.isNull("transactionHash"))
        val plan = result.getJSONObject("plan")
        val reviewed = access.native("prepareBuySettlement", "value" to plan.toString())
        check(samePlan(reviewed, plan))
        saved.put("settlement", gatewayJson("result" to result))
        return save(order)
    }

    fun submit(reviewedId: String): JSONObject {
        val order = current()
        check(order.text("state") in setOf("BASE_USDC_RECEIVED", "CONVERTING_TO_ZEC"))
        val saved = local(order)
        val c = saved.getJSONObject("conversion")
        val settlement = saved.getJSONObject("settlement")
        val result = settlement.getJSONObject("result")
        val plan = result.getJSONObject("plan")
        check(c.text("recipient") == transparent && plan.text("planId") == reviewedId && result.text("status") == "review")
        checkResult(order, c, result)
        val sig = signed(plan) ?: run {
            check(settlement.isNull("signature") && order.text("state") == "BASE_USDC_RECEIVED")
            val prepared = access.native("prepareBuySettlement", "value" to plan.toString())
            check(samePlan(prepared, plan))
            val auth = access.native("authorizeBuySettlement", "proposalId" to reviewedId, "confirm" to true)
            check(auth.text("planId") == reviewedId)
            auth.text("signature").also { check(it.matches(signaturePattern)) }
        }
        check(settlement.isNull("signature") || settlement.text("signature") == sig)
        settlement.put("signature", sig)
        save(order)
        check(plan.getLong("validBefore") > gatewayNow()) { "This approval expired. Check its status to recover the purchase." }
        val next = access.request("buys/settlement/submit", gatewayJson("plan" to plan, "signature" to sig))
        checkResult(order, c, next, result)
        settlement.put("result", next)
        save(order)
        return current()
    }

    fun status(): JSONObject {
        val order = current()
        val saved = local(order)
        val entry = saved.optJSONObject("settlement") ?: return order
        val previous = entry.getJSONObject("result")
        val plan = previous.getJSONObject("plan")
        signed(plan)?.let { signature ->
            check(entry.isNull("signature") || entry.text("signature") == signature)
            entry.put("signature", signature)
            save(order)
        }
        val result = access.request("buys/settlement/status", gatewayJson("plan" to plan))
        checkResult(order, saved.getJSONObject("conversion"), result, previous)
        entry.put("result", result)
        return save(order)
    }

    fun recover(): JSONObject {
        val order = status()
        val saved = local(order)
        val entry = saved.optJSONObject("settlement") ?: return order
        check(order.text("state") == "BASE_RECOVERY" || entry.getJSONObject("result").text("status") in setOf("expired","reverted","replaced"))
        val plan = entry.getJSONObject("result").getJSONObject("plan")
        val sig = entry.text("signature")
        check(sig.matches(signaturePattern))
        // The saved plan and signature survive a timeout. Only reconciled status can retire them.
        access.request("buys/settlement/recover", gatewayJson("plan" to plan, "signature" to sig))
        return current()
    }
}
