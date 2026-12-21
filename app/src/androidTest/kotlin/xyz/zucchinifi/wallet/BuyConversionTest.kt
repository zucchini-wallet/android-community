package xyz.zucchinifi.wallet

import androidx.test.ext.junit.runners.AndroidJUnit4
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.io.IOException
import java.time.Instant
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class BuyConversionTest {
    private class Provider : BuyConversionAccess {
        val orderId = UUID.randomUUID().toString()
        val swap = UUID.randomUUID().toString()
        val payer = "0x" + "11".repeat(20)
        val deposit = "0x" + "22".repeat(20)
        val recipient = "t1" + "A".repeat(33)
        var saved = gatewayJson("buyOrderId" to orderId, "state" to "BASE_USDC_RECEIVED", "baseRecipientAddress" to payer,
            "peerQuote" to gatewayJson("estimatedUsdcAmountAtomic" to "25000000"), "serviceFeeTerms" to gatewayJson(
                "version" to 1, "refundable" to false, "additionalToPeerReferral" to true, "amountMicrounits" to "1000000",
                "treasury" to "0xfb830ecd5e076848da900c6775067453e21cdbb3"))
        val plan = gatewayJson("buyOrderId" to orderId, "swapOrderId" to swap, "planId" to UUID.randomUUID().toString(),
            "payer" to payer, "deposit" to deposit, "serviceFee" to "1000000", "total" to "25000000", "chainId" to 8453,
            "adapter" to "0xf4cda2d695112f74525a43080f91e9dca0cdc4f4","token" to "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
            "treasury" to "0xfb830ecd5e076848da900c6775067453e21cdbb3", "validAfter" to gatewayNow()-5,
            "validBefore" to gatewayNow()+300)
            .apply { for (k in listOf("nonce","salt","purchaseId","conversionId")) put(k,"0x"+"33".repeat(32)) }
        val client get() = BuyConversion(this,recipient,orderId)
        var approval: JSONObject? = null
        var crashAfterLocalSign = false
        var timeoutOnSubmit = false
        var signatures = 0
        val submitted = mutableListOf<String>()

        override fun current() = JSONObject(saved.toString())
        override fun save(order: JSONObject) {
            if (crashAfterLocalSign && approval != null) throw IOException("disk interrupted")
            saved = JSONObject(order.toString())
        }

        override fun request(path: String, body: JSONObject): JSONObject = when(path) {
            "swaps/quotes" -> {
                assertEquals(recipient, body.text("recipientAddress"))
                assertEquals(payer, body.text("refundAddress"))
                assertEquals("24000000", body.text("amountAtomic"))
                gatewayJson("provider" to "near_one_click", "integrity" to "provider_signature_verified", "mode" to "execution",
                    "originAsset" to body.text("originAssetId"), "destinationAsset" to body.text("destinationAssetId"),
                    "orderId" to swap, "providerSignature" to "fixture", "providerQuoteId" to "fixture",
                    "quote" to gatewayJson("amountInAtomic" to "24000000","amountOutAtomic" to "20000","minimumAmountOutAtomic" to "19900",
                        "deposit" to gatewayJson("address" to deposit, "deadline" to Instant.ofEpochSecond(gatewayNow()+1800).toString())))
            }
            "buys/settlement/prepare", "buys/settlement/status" -> gatewayJson("status" to "review", "plan" to plan)
            "buys/settlement/submit" -> {
                assertTrue(sameBuyJson(body.getJSONObject("plan"), plan))
                submitted.add(body.text("signature"))
                if (timeoutOnSubmit) throw IOException("lost response")
                gatewayJson("status" to "submitted", "plan" to plan, "transactionHash" to "0x"+"ab".repeat(32))
            }
            else -> error("Unexpected provider route")
        }

        override fun native(method: String, vararg fields: Pair<String, Any>): JSONObject {
            val params = fields.toMap()
            return when(method) {
                "prepareBuySettlement" -> JSONObject(params.getValue("value") as String)
                "readBuySettlementAuthorization" -> gatewayJson("authorization" to (approval ?: JSONObject.NULL))
                "authorizeBuySettlement" -> {
                    assertEquals(true,params["confirm"])
                    assertEquals(plan.text("planId"),params["proposalId"])
                    signatures++
                    gatewayJson("planId" to plan.text("planId"), "signature" to "0x"+"bb".repeat(65)).also { approval=it }
                }
                else -> error("Unexpected native call")
            }
        }
    }

    @Test fun interruptedJournalAndProviderResponseReuseOneApproval() {
        val p = Provider()
        p.client.quote()
        p.client.review()
        assertEquals(0,p.signatures)
        val id = p.plan.text("planId")
        p.crashAfterLocalSign = true
        assertTrue(runCatching { p.client.submit(id) }.isFailure)
        assertEquals(1,p.signatures)
        assertTrue(p.submitted.isEmpty())
        p.crashAfterLocalSign = false
        assertTrue(runCatching { p.client.quote() }.isFailure)
        p.client.status()
        assertEquals(p.approval!!.text("signature"),p.saved.getJSONObject("_local").getJSONObject("settlement").text("signature"))
        p.timeoutOnSubmit = true
        assertTrue(runCatching { p.client.submit(id) }.isFailure)
        p.timeoutOnSubmit = false
        p.client.submit(id)
        assertEquals(1,p.signatures)
        assertEquals(2,p.submitted.size)
        assertEquals(p.submitted.first(),p.submitted.last())
        assertTrue(runCatching { p.client.submit(id) }.isFailure)
    }

    @Test fun changedSponsorTermsAndExpiredOrForeignReviewsCannotSign() {
        val p = Provider()
        p.client.quote()
        val c = p.saved.getJSONObject("_local").getJSONObject("conversion")
        for ((key, value) in listOf("payer" to p.deposit,"treasury" to p.payer,"deposit" to p.payer,"serviceFee" to "0",
            "chainId" to 1,"chainId" to "8453","chainId" to 8453.1,"swapOrderId" to p.orderId,"validBefore" to c.getLong("expiry"))) {
            assertTrue(key,runCatching { checkBuyPlan(p.saved,c,JSONObject(p.plan.toString()).put(key,value)) }.isFailure)
        }
        p.client.review()
        assertTrue(runCatching { p.client.submit(UUID.randomUUID().toString()) }.isFailure)
        assertEquals(0,p.signatures)
    }

    @Test fun recoveryRetiresOnlyExactApprovalAndCannotChargeTheFeeAgain() {
        val p = Provider()
        p.client.quote()
        p.client.review()
        p.client.submit(p.plan.text("planId"))
        fun recovered(fee: String, total: String): JSONObject = JSONObject(p.saved.toString()).put("recovery",
            gatewayJson("recoveryId" to UUID.randomUUID().toString(), "retiredSwapOrderIds" to JSONArray().put(p.swap), "total" to total,
                "serviceFee" to fee, "evidenceKey" to "refund:0x"+"aa".repeat(32)+":1", "finalizedBlock" to 42))
        assertTrue(runCatching { reconcileBuyRecovery(p.saved,recovered("1000000","24000000")) }.isFailure)
        assertTrue(runCatching { reconcileBuyRecovery(p.saved,recovered("0","25000000")) }.isFailure)
        val ok = recovered("0","24000000")
        reconcileBuyRecovery(p.saved,ok)
        val local = ok.getJSONObject("_local")
        assertTrue(local.isNull("settlement") && local.isNull("conversion"))
        assertEquals(p.swap,local.getJSONArray("retired").getJSONObject(0).getJSONObject("conversion").text("id"))
    }
}
