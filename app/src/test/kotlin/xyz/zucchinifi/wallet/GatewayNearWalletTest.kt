package xyz.zucchinifi.wallet

import java.util.Locale
import org.junit.Assert.*
import org.junit.Test

class GatewayNearWalletTest {
    @Test fun localizedDecimalInputPreservesExactQuantity() {
        assertEquals("0.0025", nearAmount(" ,0025 ", Locale.GERMANY))
        assertEquals("0.1", nearAmount(".1", Locale.US))
        assertEquals("12.345", nearAmount("١٢.٣٤٥", Locale.US))
        assertEquals("1,000", nearAmount("1,000", Locale.US))
        assertEquals("1.234.56", nearAmount("1.234,56", Locale.GERMANY))
        listOf("1,000", "1.234.56", "1e5", "0", "-1", "0.000000001", "123456789".repeat(20)).forEach {
            assertNotNull(it, nearAmountError(it, 8, "100000000", false))
        }
    }

    @Test fun availableBalanceLimitsSpendAndFundingLeavesFeeRoom() {
        assertNull(nearAmountError("0.00000001", 8, "1", false))
        assertNotNull(nearAmountError("0.00000001", 8, "1", true))
        assertNotNull(nearAmountError("0.00000002", 8, "1", false))
        assertNotNull(nearAmountError("1", 8, null, true))
        assertNull(nearAmountError("1.000000000000000001", 18, "1000000000000000001", false))
        val aboveLedgerLimit = "340282366920938463463374607431768211456"
        assertNotNull(nearAmountError(aboveLedgerLimit, 0, aboveLedgerLimit, false))
    }

    @Test fun recipientRejectsHiddenDirectionsAndTruncation() {
        assertTrue(nearRecipientValid("  recipient1  "))
        listOf("", "   ", "rec ipient", "rec\nip", "a\u202Eb", "a\u200Bb", "x".repeat(513)).forEach {
            assertFalse(nearRecipientValid(it))
        }
    }

    @Test fun accountMatchAloneDoesNotIndicateInternalConversion() {
        assertEquals(NearRoute.FUND, nearRoute("fund", GatewayOperations.ZEC, "self", "self"))
        assertEquals(NearRoute.CONVERT, nearRoute("pay", GatewayOperations.ZEC, "self", "self"))
        assertEquals(NearRoute.SEND, nearRoute("pay", "base-usdc", "self", "self"))
        assertEquals(NearRoute.SEND, nearRoute("pay", GatewayOperations.ZEC, "external", "self"))
    }

    @Test fun unknownOrSignedSubmissionsNeverEnableAnotherApproval() {
        for (state in listOf("QUOTED", "AWAITING_DEPOSIT", "PREPARED")) {
            val unresolved = NearOrderActions(state, false, null, false, false)
            assertFalse(unresolved.cancellable)
            assertFalse(unresolved.reviewable)
            assertFalse(unresolved.recoverable)
            val signed = unresolved.copy(signed = true)
            assertFalse(signed.cancellable)
            assertFalse(signed.reviewable)
            assertTrue(signed.recoverable)
            val unsigned = unresolved.copy(signed = false)
            assertTrue(unsigned.reviewable)
            assertEquals(state != "PREPARED", unsigned.cancellable)
            assertFalse(unsigned.copy(authorized = true).cancellable)
            assertFalse(unsigned.copy(deposited = true).reviewable)
            assertFalse(unsigned.copy(deposited = true).cancellable)
        }
    }

    @Test fun onlyUnsignedPendingQuotesOfferCancellationWithoutApproval() {
        val pending = NearOrderActions("QUOTE_PENDING", false, false, false, false)
        assertTrue(pending.cancellable)
        assertFalse(pending.reviewable)
        assertFalse(pending.copy(signed = null).cancellable)
        assertFalse(pending.copy(signed = true).cancellable)
        assertFalse(pending.copy(authorized = true).cancellable)
        assertFalse(pending.copy(deposited = true).cancellable)
        assertFalse(pending.copy(safeToRetry = true).cancellable)
    }

    @Test fun processingAndFinishedOrdersCannotResubmit() {
        val pending = NearOrderActions("QUOTE_PENDING", false, false, false, false)
        assertTrue(pending.recoverable)
        assertTrue(pending.copy(state = "RECOVERY_REQUIRED").recoverable)
        for (state in listOf("SUBMITTED", "PROCESSING")) {
            assertFalse(pending.copy(state = state, signed = true).recoverable)
        }
        for (state in listOf("COMPLETE", "REFUNDED", "EXPIRED", "FAILED", "CANCELLED")) {
            assertFalse(pending.copy(state = state).terminal)
            val finished = pending.copy(state = state, safeToRetry = true, signed = true)
            assertTrue(finished.terminal)
            assertFalse(finished.reviewable)
            assertFalse(finished.recoverable)
        }
    }
}
