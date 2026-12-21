package xyz.zucchinifi.wallet

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class GatewayBuyFlowTest {
    private fun marketplace(): JSONObject {
        val rails = GatewayPurchases.rails.map {
            gatewayJson("rail" to it, "available" to false, "supported" to true, "marketplaceAvailable" to true,
                "estimatedUsdcAmountAtomic" to JSONObject.NULL, "expiresAt" to JSONObject.NULL)
        }
        return gatewayJson("rails" to JSONArray(rails), "recommendedRail" to JSONObject.NULL,
            "fiatAmount" to "25.00", "fiatCurrency" to "USD", "checkedAt" to gatewayNow())
    }

    @Test fun marketListingsCannotActAsExecutableOffersOrExposeUnverifiedAmounts() {
        val result = marketplace()
        assertEquals(listOf("Cash App","Venmo","Wise","Revolut"),
            (GatewayPurchases.checkAvailability(result, "25.00", "USD") as BuyOptions.Marketplace).methods)
        val offer = result.getJSONArray("rails").getJSONObject(1)
        offer.put("estimatedUsdcAmountAtomic", "24000000")
        assertThrows(IllegalStateException::class.java) { GatewayPurchases.checkAvailability(result,"25.00","USD") }
        offer.put("available",true).put("expiresAt",gatewayNow()+120)
        result.put("recommendedRail","venmo")
        val both = GatewayPurchases.checkAvailability(result,"25.00","USD") as BuyOptions.Quotes
        assertEquals("Venmo", both.rails.single().title)
        assertEquals("24", both.rails.single().estimate)
        assertEquals(listOf("Cash App","Wise","Revolut"), both.listedMethods)
        offer.put("expiresAt",gatewayNow()-1)
        assertThrows(IllegalStateException::class.java) { GatewayPurchases.checkAvailability(result,"25.00","USD") }
    }

    private fun order(state: String): JSONObject = gatewayJson("buyOrderId" to UUID.randomUUID().toString(),
        "rail" to "wise", "fiatAmount" to "25.00", "fiatCurrency" to "USD", "baseRecipientAddress" to "0x" + "1".repeat(40),
        "createdAt" to 100L, "updatedAt" to 101L, "state" to state,
        "peerIntentHash" to ("0x" + "1".repeat(64)), "serviceFeeTerms" to gatewayJson("version" to 1),
        "peerQuote" to gatewayJson("makerOffchainId" to "reference", "estimatedUsdcAmountAtomic" to "24000000"))
    private fun copy(value: JSONObject) = JSONObject(value.toString())

    @Test fun refreshBindsTheSellerAmountIntentAndDeviceRecoveryFields() {
        val server = order("AWAITING_FIAT")
        val original = copy(server).put("_local",gatewayJson("cancelRequested" to true))
        val successor = copy(server).put("state","CANCEL_PENDING").put("updatedAt",102L)
        GatewayPurchases.bindRefreshedOrder(original,successor)
        assertTrue(successor.getJSONObject("_local").getBoolean("cancelRequested"))
        for (edited in listOf(copy(server).put("fiatAmount","50.00"),
            copy(server).put("peerIntentHash","0x"+"3".repeat(64)), copy(server).put("_local",JSONObject.NULL),
            copy(server).put("state","QUOTED"), copy(server).put("updatedAt",99L),
            copy(server).also { it.getJSONObject("peerQuote").put("makerOffchainId","other") })) {
            assertThrows(IllegalStateException::class.java) { GatewayPurchases.bindRefreshedOrder(original, edited) }
        }
        val paid = copy(server).put("state", "BASE_USDC_RECEIVED")
        assertThrows(IllegalStateException::class.java) { GatewayPurchases.bindRefreshedOrder(paid, copy(server)) }
    }

    @Test fun attestationCanEnterCancellationWithoutReopeningSellerPayment() {
        val attesting = order("ATTESTING")
        GatewayPurchases.bindRefreshedOrder(attesting, copy(attesting).put("state", "CANCEL_PENDING"))
        assertThrows(IllegalStateException::class.java) {
            GatewayPurchases.bindRefreshedOrder(attesting, copy(attesting).put("state", "AWAITING_FIAT"))
        }
        assertEquals("Conversion complete", buyStateLabel("SHIELDING"))
    }

    @Test fun readOnlyQuotesCanBeDiscardedButPaymentRecordsStay() {
        val row = order("DRAFT").put("peerIntentHash",JSONObject.NULL)
        assertTrue(GatewayPurchases.canDiscard(row))
        assertFalse(GatewayPurchases.canDiscard(copy(row).put("state","AWAITING_FIAT")))
        assertFalse(GatewayPurchases.canDiscard(copy(row).put("_local", gatewayJson("cancelRequested" to true))))
        assertFalse(GatewayPurchases.canDiscard(copy(row).put("swapOrderId",UUID.randomUUID().toString())))
    }

    @LiveGatewayTest @Test fun buyOptionsUseStagingWithAndroidCredentialsAndDoNotCreateAnOrder() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        assumeTrue(InstrumentationRegistry.getArguments().getString("stagingSmoke") == "true")
        val ops = GatewayOperations(GatewayClient(instrumentation.targetContext), "read-only", "mainnet")
        val options = ops.buyOptions("0x000000000000000000000000000000000000dEaD","25","USD")
        when (options) {
            is BuyOptions.Quotes -> assertTrue(options.rails.isNotEmpty())
            is BuyOptions.Marketplace -> assertTrue(options.methods.all { it in listOf("Cash App","Venmo","Wise","Revolut") })
        }
    }
}
