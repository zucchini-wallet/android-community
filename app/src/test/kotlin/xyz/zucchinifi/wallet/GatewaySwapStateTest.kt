package xyz.zucchinifi.wallet

import java.util.Locale
import org.junit.Assert.*
import org.junit.Test

class GatewaySwapStateTest {
    private val zec = GatewayAsset(GatewayOperations.ZEC, "ZEC", "zec", 8, null)
    private val external = GatewayAsset("usdc", "USDC", "base", 6, null)
    private val inputs = SwapInputs("usdc", false, "1,234567", " refund ")
    private val pending = SwapStatus("PENDING_DEPOSIT", 100, null, false, false, false)

    @Test fun routeChangesClearTheAddressAndAmount() {
        assertEquals(SwapInputs("usdc", true), inputs.reverse())
        assertEquals(SwapInputs("btc", false), inputs.select("btc"))
        assertEquals(SwapInputs("btc", true), inputs.reverse().select("btc"))
        assertThrows(IllegalArgumentException::class.java) {
            inputs.copy(selected = "btc").draft(zec, external, "wallet", Locale.GERMANY)
        }
    }

    @Test fun exactAmountsAndAddressRolesFollowTheSendingAsset() {
        assertEquals(SwapDraft(external, zec, "1234567", "wallet", "refund"),
            inputs.draft(zec, external, "wallet", Locale.GERMANY))
        val outbound = inputs.reverse().copy(amount = ".00000001", address = " recipient ")
        assertEquals(SwapDraft(zec, external, "1", "recipient", "wallet"),
            outbound.draft(zec, external, "wallet", Locale.US))
        for (amount in listOf("0", "-1", "1,000.50", ".0000001", "1e3")) {
            assertThrows(IllegalArgumentException::class.java) {
                inputs.copy(amount = amount).draft(zec, external, "wallet", Locale.US)
            }
        }
    }

    @Test fun invalidExternalAddressesAreNeverQuoted() {
        for (address in listOf("", " ", "two addresses", "line\nbreak", "spoof\u202Etext", "x".repeat(2049))) {
            assertFalse(inputs.copy(address = address).validAddress())
        }
        assertThrows(IllegalArgumentException::class.java) { inputs.draft(zec, external, "", Locale.GERMANY) }
    }

    @Test fun onlyAnActiveUnpaidOrderCanShowDepositInstructions() {
        assertTrue(pending.canDeposit(99, false))
        assertFalse(pending.canDeposit(100, false))
        assertFalse(pending.canDeposit(99, true))
        assertFalse(pending.copy(archived = true).canDeposit(99, false))
        for (status in listOf(pending.copy(detected = true), pending.copy(hasTransaction = true),
            pending.copy(submission = "submitted"), pending.copy(submission = "unknown"),
            pending.copy(state = "INCOMPLETE_DEPOSIT"), pending.copy(state = "PROCESSING"),
            pending.copy(state = "KNOWN_DEPOSIT_TX"), pending.copy(state = "SUCCESS"),
            pending.copy(state = "FAILED"), pending.copy(state = "REFUNDED"))) {
            assertFalse(status.unpaid)
            assertFalse(status.canDeposit(99, false))
            assertNotEquals("Awaiting deposit", status.label(99))
            assertNotEquals("Expired", status.label(101))
        }
    }
}
