package xyz.zucchinifi.wallet

import androidx.test.ext.junit.runners.AndroidJUnit4
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class BuyEvidenceTest {
    private val tx = "0x" + "12".repeat(32)
    private val intent = "0x" + "ab".repeat(32)
    private fun base(state: String) = gatewayJson("chainId" to 8453, "state" to state, "transactionHash" to tx)

    @Test fun reservationRequiresAnIntentWhenConfirmedAndAnOnChainTransactionForAnExplorerLink() {
        val reservation = base("PREPARED").put("intentHash", JSONObject.NULL)
        assertNotNull(BuyEvidence.reservation(reservation))
        assertNull(BuyEvidence.explorerUrl(reservation))
        reservation.put("state", "SUBMITTED")
        assertEquals("https://basescan.org/tx/$tx", BuyEvidence.explorerUrl(reservation))
        reservation.put("state", "CONFIRMED")
        assertTrue(runCatching { BuyEvidence.reservation(reservation) }.isFailure)
        reservation.put("intentHash", intent)
        assertEquals(reservation, BuyEvidence.reservation(reservation))
        reservation.put("transactionHash", "https://example.org")
        assertNull(BuyEvidence.explorerUrl(reservation))
    }

    @Test fun receiptsCannotBeReusedAcrossChainsOrOperationTypes() {
        val cancellation = base("CANCELLED")
        assertEquals(cancellation, BuyEvidence.cancellation(cancellation))
        assertTrue(runCatching { BuyEvidence.reservation(cancellation) }.isFailure)
        assertTrue(runCatching { BuyEvidence.fulfillment(cancellation) }.isFailure)
        for (wrong in listOf("8453", 84532, 8453.1)) {
            assertNull(BuyEvidence.explorerUrl(base("PENDING").put("chainId", wrong)))
        }
        val replaced = base("PENDING").put("explorerUrl", "https://example.org")
        assertNull(BuyEvidence.explorerUrl(replaced))
    }

    @Test fun fulfillmentRequiresCanonicalPositiveUsdcUnits() {
        for (wrong in listOf<Any>("00","0","1.1",123,"1".repeat(79))) {
            val r = base("CONFIRMED").put("receivedAmountMicrounits", wrong)
            assertTrue(runCatching { BuyEvidence.fulfillment(r) }.isFailure)
        }
        val r = base("CONFIRMED").put("receivedAmountMicrounits", "10000000")
        assertEquals(r, BuyEvidence.fulfillment(r))
        assertTrue(runCatching { BuyEvidence.cancellation(r) }.isFailure)
    }
}
