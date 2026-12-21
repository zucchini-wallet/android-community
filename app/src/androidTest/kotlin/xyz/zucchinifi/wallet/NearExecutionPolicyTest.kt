package xyz.zucchinifi.wallet

import androidx.test.ext.junit.runners.AndroidJUnit4
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class NearExecutionPolicyTest {
    @Test fun expiredReadRenewsOnlyOnceAndWritesNeverReplay() {
        var calls = 0
        val result = retryPrivateRead(true) {
            if (++calls == 1) throw GatewayFailure(401, "intents_private_session_expired")
            "ok"
        }
        assertEquals("ok", result)
        assertEquals(2, calls)
        for ((read, code, count) in listOf(
            Triple(true, "intents_private_session_expired", 2),
            Triple(false, "intents_private_session_expired", 1),
            Triple(true, "client_not_allowed", 1),
        )) {
            calls = 0
            val failure = runCatching { retryPrivateRead<Unit>(read) {
                ++calls
                throw GatewayFailure(401, code)
            } }.exceptionOrNull()
            assertEquals(code, (failure as GatewayFailure).code)
            assertEquals(count, calls)
        }
    }

    private fun caps() = gatewayJson("version" to 1, "network" to "mainnet", "fundingSource" to "shielded-zcash",
        "confidential" to gatewayJson("available" to true, "executionEnabled" to true))

    @Test fun onlyExplicitConfidentialMainnetExecutionIsAccepted() {
        assertTrue(NearChecks.executionEnabled(caps()))
        for ((field, value) in listOf("version" to 2, "network" to "testnet", "fundingSource" to "base",
            "confidential" to JSONObject.NULL)) {
            assertFalse(field, NearChecks.executionEnabled(caps().put(field, value)))
        }
        for (flag in listOf("available", "executionEnabled")) {
            for (bad in listOf(false, "true", 1, JSONObject.NULL)) {
                val response = caps()
                response.getJSONObject("confidential").put(flag, bad)
                assertFalse(NearChecks.executionEnabled(response))
            }
            val response = caps()
            response.getJSONObject("confidential").remove(flag)
            assertFalse(NearChecks.executionEnabled(response))
        }
    }

    private fun operation(fund: Boolean) = gatewayJson("operationId" to "A", "mode" to "execution",
        "kind" to if (fund) "fund" else "pay", "state" to if (fund) "AWAITING_DEPOSIT" else "PREPARED",
        "quote" to gatewayJson("providerSignature" to "reviewed"),
        "evidence" to gatewayJson("intentHash" to "reviewed-hash", "destinationTransactionHashes" to JSONArray(),
            "refundTransactionHashes" to JSONArray()))

    @Test fun interruptedPaymentsUseTheSavedSignatureOrFundingRecord() {
        val record = gatewayJson("operation" to operation(true))
        assertFalse(NearChecks.hasSubmission(record, listOf(gatewayJson("requestId" to "B"))))
        assertTrue(NearChecks.hasSubmission(record, listOf(gatewayJson("requestId" to "A"))))
        for (key in listOf("localFunding","originTransactionHash")) {
            assertTrue(NearChecks.hasSubmission(JSONObject(record.toString()).put(key, "saved"), emptyList()))
        }
        record.getJSONObject("operation").getJSONObject("evidence").put("fundingTransactionHash","saved")
        assertTrue(NearChecks.hasSubmission(record, emptyList()))
    }

    @Test fun pendingDraftNeedsServerAcknowledgementAndNoSpendingEvidenceToCancel() {
        fun pending() = gatewayJson("mode" to "execution", "state" to "QUOTE_PENDING",
            "createdAtEpochSeconds" to 1, "quote" to JSONObject.NULL, "authorization" to JSONObject.NULL,
            "evidence" to gatewayJson("safeToRetry" to false, "destinationTransactionHashes" to JSONArray(),
                "refundTransactionHashes" to JSONArray()))
        assertTrue(unusedNearDraft(pending()))
        val local = pending().put("createdAtEpochSeconds", 0)
        assertFalse(unusedNearDraft(local))
        assertTrue(unusedNearDraft(local, localPlaceholder = true))
        assertFalse(unusedNearDraft(pending(), localPlaceholder = true))
        assertFalse(unusedNearDraft(pending().put("quote", JSONObject())))
        assertFalse(unusedNearDraft(pending().put("authorization", JSONObject())))
        assertFalse(unusedNearDraft(pending().put("mode", "preview")))
        for (field in listOf("fundingTransactionHash", "nearTransactionHash", "intentHash", "confirmation",
            "providerStatus", "destinationTransactionHashes", "refundTransactionHashes", "safeToRetry")) {
            val order = pending()
            order.getJSONObject("evidence").put(field, if (field.endsWith("Hashes")) JSONArray().put("tx") else "observed")
            assertFalse(field, unusedNearDraft(order))
            order.put("createdAtEpochSeconds", 0)
            assertFalse(field, unusedNearDraft(order, localPlaceholder = true))
        }
        for (state in listOf("QUOTED", "AWAITING_DEPOSIT")) {
            val order = pending().put("state", state).put("quote", JSONObject())
            val evidence = order.getJSONObject("evidence")
            evidence.put("providerStatus", "PENDING_DEPOSIT")
            assertTrue(unusedNearDraft(order))
            evidence.put("providerStatus", "KNOWN_DEPOSIT_TX")
            assertFalse(unusedNearDraft(order))
        }
    }

    @Test fun staleApprovalCannotSignAfterChangeOrSettlement() {
        for (fund in listOf(true,false)) {
            val reviewed = operation(fund)
            NearChecks.requireReviewedOrder(reviewed, operation(fund))
            fun reject(block: (JSONObject) -> Unit) {
                val changed = operation(fund)
                block(changed)
                assertThrows(IllegalStateException::class.java) { NearChecks.requireReviewedOrder(reviewed, changed) }
            }
            reject { it.put("operationId", "B") }
            reject { it.put("state", "PROCESSING") }
            reject { it.getJSONObject("quote").put("providerSignature", "replacement") }
            reject { it.getJSONObject("evidence").getJSONArray("destinationTransactionHashes").put("already-sent") }
            reject { it.getJSONObject("evidence").put("fundingTransactionHash", "already-funded") }
            if (!fund) reject { it.getJSONObject("evidence").put("intentHash", "replacement") }
        }
    }
}
