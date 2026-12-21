package xyz.zucchinifi.wallet

import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicReference

@RunWith(AndroidJUnit4::class)
class ZcashWalletFlowTest {
    private val txId = "e1".repeat(32)

    private fun status(uncertain: Boolean = false): JSONObject = JSONObject()
        .put("network", "testnet").put("address", "wallet-address").put("birthdayHeight", 1_000_000)
        .put("syncedHeight", 1_000_010).put("tipHeight", 1_000_010).put("synchronized", true)
        .put("balanceZatoshis", 125_000_000L).put("spendableZatoshis", 100_000_000L)
        .put("receivers", JSONObject().put("unified", "wallet-address"))
        .put("perPoolZatoshis", JSONObject().put("orchard", 125_000_000L).put("transparent", JSONObject.NULL))
        .put("publicAccounts", JSONObject().put("base", JSONObject().put("address", "base-test-address")))
        .put("transparentDiscovery", JSONObject().put("enabled", false).put("synchronized", false))
        .put("transactions", JSONArray())
        .put("lastSubmissionStatus", if (uncertain) "submission_unknown" else JSONObject.NULL)
        .put("lastSubmissionTxid", if (uncertain) txId else JSONObject.NULL)

    @Test fun amountsAndUnknownPoolBalancesAreExact() {
        assertEquals(1L, ZcashAmount.parse("0.00000001"))
        assertEquals(2_100_000_000_000_000L, ZcashAmount.parse("21000000"))
        for (invalid in listOf("", "1e2", "-1", "0", "1.000000001", "21000000.00000001", "0x1", "NaN", " 1")) {
            assertNull(invalid, ZcashAmount.parse(invalid))
        }
        assertEquals("0.00000001", ZcashAmount.format(1L))
        val snapshot = ZcashSnapshot.read(status(true), "testnet")
        assertEquals(125_000_000L, snapshot.total)
        assertEquals(100_000_000L, snapshot.available)
        assertNull(snapshot.pools["transparent"])
        assertEquals(txId, snapshot.uncertainTx)
        assertThrows(IllegalArgumentException::class.java) { ZcashSnapshot.read(status(), "mainnet") }
    }

    private fun main(block: () -> Unit) {
        InstrumentationRegistry.getInstrumentation().runOnMainSync(block)
    }

    private fun await(condition: () -> Boolean) {
        val until = SystemClock.elapsedRealtime() + 6_000
        do {
            var ready = false
            main { ready = condition() }
            if (ready) return
            SystemClock.sleep(25)
        } while (SystemClock.elapsedRealtime() < until)
        fail("Wallet state did not settle")
    }

    @Test fun cancellationCannotSubmitAndApprovalUsesTheReviewedProposal() {
        val events = CopyOnWriteArrayList<Pair<String, JSONObject>>()
        val engine: (String, JSONObject) -> JSONObject = { operation, fields ->
            events.add(operation to fields)
            when (operation) {
                "sync", "status" -> status()
                "parsePaymentRequest" -> JSONObject().put("recipient", fields.getString("uri")).put("transparent", false)
                "propose" -> JSONObject().put("proposalId", "reviewed-id").put("kind", "transfer")
                    .put("recipient", fields.getString("recipient")).put("amountZatoshis", fields.getLong("amountZatoshis"))
                    .put("feeZatoshis", 10_000).put("memo", fields.getString("memo"))
                    .put("sourcePools", JSONArray().put("orchard")).put("destinationPool", "ironwood")
                    .put("expiresAt", System.currentTimeMillis() / 1000 + 120)
                "submit" -> JSONObject().put("txid", txId).put("status", "submitted")
                else -> error(operation)
            }
        }
        val slot = AtomicReference<ZcashWalletController>()
        main { slot.set(ZcashWalletController("test-session", "testnet", bridge = engine)) }
        val controller = slot.get()
        try {
            await { controller.snapshot?.synced == true }
            main {
                controller.changeRecipient("test-recipient")
                controller.changeAmount("0.1")
                controller.prepareSend(false) {}
            }
            await { controller.review != null && !controller.busy }
            main {
                controller.cancelReview()
                controller.submit("reviewed-id") { fail("Cancelled payment submitted") }
                controller.prepareSend(false) {}
            }
            await { controller.review != null && !controller.busy }
            main {
                controller.submit("another-id") { fail("Wrong payment submitted") }
                controller.submit("reviewed-id") {}
                controller.submit("reviewed-id") { fail("Duplicate payment submitted") }
            }
            await { controller.submitted == txId && !controller.busy }
            assertEquals(1, events.count { it.first == "submit" })
            assertEquals("reviewed-id", events.single { it.first == "submit" }.second.getString("proposalId"))
            assertTrue(events.all { it.second.getString("sessionId") == "test-session" })
        } finally { main { controller.close() } }
    }

    @Test fun publicReceiptTrackingAndReviewRequireSeparateActionsBeforeShielding() {
        val events = CopyOnWriteArrayList<String>()
        var tracking = false
        val slot = AtomicReference<ZcashWalletController>()
        main {
            slot.set(ZcashWalletController("test-session", "testnet") { operation, fields ->
                events.add(operation)
                if (operation == "setTransparentDiscovery") tracking = fields.getBoolean("enabled")
                when (operation) {
                    "sync", "status", "setTransparentDiscovery", "syncTransparent" -> status().apply {
                        getJSONObject("transparentDiscovery").put("enabled", tracking).put("synchronized", tracking)
                        if (tracking) {
                            getJSONObject("perPoolZatoshis").put("transparent", 270_000L)
                            getJSONObject("receivers").put("transparent", "legacy-test-address")
                            put("legacySpendableZatoshis", 270_000L)
                        }
                    }
                    "proposeShielding" -> JSONObject().put("proposalId", "shield-proposal").put("kind", "shielding")
                        .put("recipient", "wallet-address").put("amountZatoshis", 260_000L).put("feeZatoshis", 10_000L)
                        .put("sourcePools", JSONArray().put("transparent")).put("destinationPool", "orchard")
                        .put("expiresAt", System.currentTimeMillis() / 1000 + 120)
                    "submit" -> {
                        assertEquals("shield-proposal", fields.getString("proposalId"))
                        JSONObject().put("status", "submitted").put("txid", txId)
                    }
                    else -> error(operation)
                }
            })
        }
        val c = slot.get()
        try {
            await { c.snapshot?.synced == true }
            main { c.prepareShield { fail("Receipt tracking must be enabled first") } }
            await { !c.busy && c.error != null }
            assertFalse("proposeShielding" in events)
            main { c.setTransparentDiscovery(true) }
            await { c.snapshot?.transparentSynced == true && !c.busy }
            assertFalse("proposeShielding" in events)
            main { c.prepareShield {} }
            await { c.review?.kind == "shielding" && !c.busy }
            assertFalse("submit" in events)
            main { c.cancelReview(); c.submit("shield-proposal") { fail("Cancelled review submitted") } }
            assertFalse("submit" in events)
            main { c.prepareShield {} }
            await { c.review != null && !c.busy }
            main { c.submit("shield-proposal") {} }
            await { c.submitted == txId && !c.busy }
            assertEquals(1, events.count { it == "submit" })
        } finally { main { c.close() } }
    }

    @Test fun closingDuringScanDropsTheLateResult() {
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val exited = CountDownLatch(1)
        val slot = AtomicReference<ZcashWalletController>()
        main {
            slot.set(ZcashWalletController("old-session", "testnet") { operation, _ ->
                if (operation == "sync") {
                    entered.countDown()
                    try { check(release.await(10, TimeUnit.SECONDS)) } finally { exited.countDown() }
                }
                status()
            })
        }
        try {
            assertTrue(entered.await(6, TimeUnit.SECONDS))
            main { slot.get().close() }
            release.countDown()
            assertTrue(exited.await(6, TimeUnit.SECONDS))
            await { !slot.get().syncing }
            main { assertNull(slot.get().snapshot); assertNull(slot.get().review); assertNull(slot.get().detail) }
        } finally {
            release.countDown()
            main { slot.get().close() }
        }
    }

    @Test fun onlyConfidentialFundingRequiresNearRecovery() {
        fun read(kind: String, ledger: String?, uncertain: Boolean = true) = ZcashSnapshot.read(
            status(uncertain).put("network", "mainnet").put("lastSubmissionContext",
                JSONObject().put("kind", kind).put("ledger", ledger)), "mainnet")
        val funding = read("intents_funding", "confidential")
        assertEquals(txId, funding.uncertainTx)
        assertTrue(funding.uncertainNearFunding)
        assertFalse(funding.canRetryFromActivity(txId, null))
        assertFalse(read("intents_funding", "confidential", false).uncertainNearFunding)
        assertTrue(read("intents_funding", null).canRetryFromActivity(txId, null))
        assertTrue(read("intents_funding", "public").canRetryFromActivity(txId, null))
        assertTrue(read("swap_deposit", "confidential").canRetryFromActivity(txId, null))
    }

    @Test fun activityRechecksFundingContextBeforeRetryingEvenWithTheSameTxid() {
        val events = CopyOnWriteArrayList<String>()
        val context = AtomicReference<JSONObject?>()
        runWallet({ operation, _ ->
            events.add(operation)
            status(true).put("lastSubmissionContext", context.get())
        }) { controller ->
            main {
                assertTrue(controller.snapshot!!.canRetryFromActivity(txId, null))
                context.set(JSONObject().put("kind", "intents_funding").put("ledger", "confidential"))
                controller.retrySaved(txId) { fail("Activity retried confidential funding") }
            }
            await { !controller.busy && controller.snapshot?.uncertainNearFunding == true }
            main {
                assertEquals(txId, controller.snapshot?.uncertainTx)
                controller.retrySaved(txId) { fail("Activity retried a known NEAR deposit") }
                assertFalse(controller.busy)
            }
            assertFalse("retry" in events)
        }
    }

    @Test fun uncertainSubmissionCanOnlyRetryTheOriginalSavedTransaction() {
        var uncertain = true
        val events = CopyOnWriteArrayList<String>()
        val slot = AtomicReference<ZcashWalletController>()
        main {
            slot.set(ZcashWalletController("test-session", "testnet") { operation, fields ->
                events.add(operation)
                when (operation) {
                    "sync", "status" -> status(uncertain)
                    "retry" -> {
                        check(fields.getString("txid") == txId)
                        uncertain = false
                        JSONObject().put("txid", txId).put("status", "submitted")
                    }
                    else -> error(operation)
                }
            })
        }
        val controller = slot.get()
        try {
            await { controller.snapshot?.uncertainTx == txId }
            main {
                controller.retrySaved("ee".repeat(32)) { fail("Wrong transaction retried") }
                controller.prepareSend(false) {}
            }
            await { controller.error != null && !controller.busy }
            main { controller.retrySaved(txId) {} }
            await { controller.submitted == txId && controller.snapshot?.uncertainTx == null }
            assertEquals(1, events.count { it == "retry" })
            assertFalse("propose" in events)
            assertFalse("submit" in events)
        } finally { main { controller.close() } }
    }
    private fun runWallet(engine: (String, JSONObject) -> JSONObject, body: (ZcashWalletController) -> Unit) {
        val slot = AtomicReference<ZcashWalletController>()
        main { slot.set(ZcashWalletController("test-session", "testnet", bridge = engine)) }
        val c = slot.get()
        try {
            await { c.snapshot?.synced == true && !c.syncing }
            body(c)
        } finally { main { c.close() } }
    }

    private fun funded() = status().apply {
        getJSONObject("transparentDiscovery").put("enabled", true).put("synchronized", true)
        getJSONObject("receivers").put("transparent", "legacy-test-address")
        getJSONObject("perPoolZatoshis").put("transparent", 8_000_000)
        put("legacySpendableZatoshis", 1_000_000)
    }

    private fun transfer(fields: JSONObject): JSONObject {
        val target = fields.getString("recipient")
        val legacy = fields.getString("sourcePool") == "transparent"
        val both = !legacy && target.isTexRecipient()
        return JSONObject().put("proposalId", "reviewed-id").put("kind", "transfer")
            .put("recipient", target).put("amountZatoshis", fields.optLong("amountZatoshis", 990_000))
            .put("feeZatoshis", if (both) 25_000 else 10_000).put("memo", fields.getString("memo"))
            .put("sourcePools", JSONArray().put(if (legacy) "transparent" else "orchard"))
            .put("destinationPool", if (target.startsWith("t", true)) "transparent" else "orchard")
            .put("expiresAt", System.currentTimeMillis() / 1000 + 120).apply {
                if (legacy) put("sourceAddress", "legacy-test-address")
                if (both) put("firstFeeZatoshis", 15_000).put("secondFeeZatoshis", 10_000)
            }
    }

    private fun parsed(fields: JSONObject) = JSONObject().put("recipient", fields.getString("uri"))
        .put("transparent", fields.getString("uri").startsWith("t", true))

    @Test fun legacySourceRequiresSyncAndOptInAndCannotLeakToRequests() {
        for (state in listOf(status(), funded().put("legacySpendableZatoshis", 0), funded().apply {
            getJSONObject("transparentDiscovery").put("synchronized", false)
        })) {
            runWallet({ _, _ -> state }) { c ->
                main { c.selectTransparentSource(true); assertFalse(c.fromTransparent) }
            }
        }
        val events = CopyOnWriteArrayList<String>()
        runWallet({ op, fields ->
            events.add(op)
            when (op) {
                "parsePaymentRequest" -> parsed(fields)
                "proposeManual", "proposeManualMax" -> {
                    assertTrue(fields.getBoolean("allowTransparent"))
                    assertEquals("transparent", fields.getString("sourcePool"))
                    assertEquals(op != "proposeManualMax", fields.has("amountZatoshis"))
                    transfer(fields)
                }
                else -> funded()
            }
        }) { c ->
            main {
                assertFalse(c.fromTransparent)
                c.changeRecipient("textest1exchange")
                c.changeAmount("0.001")
                c.selectTransparentSource(true)
                c.prepareSend(false) { fail("Missing consent") }
            }
            await { !c.busy && c.error != null }
            assertFalse("proposeManual" in events)
            main {
                c.allowPublicRecipient(true)
                c.prepareSend(false) {}
            }
            await { !c.busy && c.review != null }
            main {
                assertEquals("legacy-test-address", c.review?.sourceAddress)
                assertNull(c.review?.firstFee)
                c.cancelReview()
                c.changeRecipient("u-shielded")
                assertFalse(c.allowTransparent)
                c.allowPublicRecipient(true)
                c.prepareSend(true) {}
            }
            await { !c.busy && c.review != null }
            main {
                assertEquals(990_000L, c.review?.amount)
                c.cancelReview()
                c.leaveSend()
                assertFalse(c.fromTransparent)
                c.selectTransparentSource(true)
                c.prefillPayment("textest1external")
            }
            await { !c.busy }
            main {
                c.selectTransparentSource(true)
                assertFalse(c.fromTransparent)
                c.changeAmount("0.001")
                c.allowPublicRecipient(true)
                c.prepareSend(false) { fail("External payment initiated a manual transfer") }
            }
            await { !c.busy && c.error != null }
            assertEquals(1, events.count { it == "proposeManual" })
            assertFalse("submit" in events)
        }
    }

    @Test fun texRequiresExactAmountAndTwoFeesMatchingTotal() {
        val events = CopyOnWriteArrayList<String>()
        runWallet({ op, fields ->
            events.add(op)
            when (op) {
                "parsePaymentRequest" -> parsed(fields)
                "proposeManual" -> transfer(fields).apply {
                    if (events.count { it == op } == 1) put("firstFeeZatoshis", 12_000)
                }
                else -> status()
            }
        }) { c ->
            main {
                c.changeRecipient("TEXTEST1EXCHANGE")
                c.changeAmount("0.001")
                c.allowPublicRecipient(true)
                c.prepareSend(true) { fail("TEX Max") }
            }
            await { !c.busy && c.error != null }
            main { c.changeMemo("forbidden"); c.prepareSend(false) { fail("TEX memo") } }
            await { !c.busy && c.error != null }
            assertFalse(events.any { it.startsWith("propose") })
            main { c.changeMemo(""); c.prepareSend(false) { fail("Inconsistent fees") } }
            await { !c.busy && c.error != null }
            main { c.prepareSend(false) {} }
            await { !c.busy && c.review != null }
            assertEquals(25_000L, c.review?.fee)
            assertEquals(15_000L, c.review?.firstFee)
            assertEquals(10_000L, c.review?.secondFee)
            assertFalse("submit" in events)
        }
    }

    @Test fun interruptedTexResumesOnlyOriginalPairAcrossReopen() {
        val funding = "a1".repeat(32)
        val events = CopyOnWriteArrayList<String>()
        var interrupted = false
        val engine: (String, JSONObject) -> JSONObject = { op, fields ->
            events.add(op)
            when (op) {
                "parsePaymentRequest" -> parsed(fields)
                "proposeManual" -> transfer(fields)
                "submit" -> {
                    interrupted = true
                    error("Simulated disconnect")
                }
                "retry" -> {
                    assertEquals(txId, fields.getString("txid"))
                    interrupted = false
                    JSONObject().put("txid", txId).put("fundingTxid", funding).put("status", "submitted")
                }
                else -> status(interrupted).apply {
                    if (interrupted) put("lastTexFundingTxid", funding).put("lastTexStage", "delivery")
                }
            }
        }
        runWallet(engine) { c ->
            main {
                c.changeRecipient("textest1exchange")
                c.changeAmount("0.001")
                c.allowPublicRecipient(true)
                c.prepareSend(false) {}
            }
            await { !c.busy && c.review != null }
            main { c.submit("reviewed-id") { fail("Disconnected") } }
            await { !c.busy && c.snapshot?.uncertainTx == txId }
            assertNull(c.review)
        }
        runWallet(engine) { c ->
            main {
                assertEquals("delivery", c.snapshot?.texStage)
                c.retrySaved(funding, txId) { fail("Wrong final ID") }
                c.retrySaved(txId) { fail("Missing funding ID") }
                c.retrySaved(txId, funding) {}
            }
            await { !c.busy && c.submitted == txId }
            assertEquals(1, events.count { it == "retry" })
            assertEquals(1, events.count { it == "submit" })
            assertEquals(1, events.count { it == "proposeManual" })
        }
    }

    @Test fun expiredTexDoesNotRetryOrInferFailure() {
        val funding = "a1".repeat(32)
        val events = CopyOnWriteArrayList<String>()
        runWallet({ op, _ ->
            events.add(op)
            status().put("lastSubmissionTxid", txId).put("lastSubmissionStatus", "expired")
                .put("lastTexFundingTxid", funding).put("lastTexStage", "expired")
        }) { c ->
            assertNull(c.snapshot?.uncertainTx)
            assertEquals(txId, c.snapshot?.expiredTexTx)
            main { c.retrySaved(txId, funding) { fail("Expired pair retried") } }
            assertFalse("retry" in events)
            assertFalse("scanTexRefunds" in events)
        }
    }

    @Test fun exchangeRefundIsAnExplicitScanAndSeparateReview() {
        val events = CopyOnWriteArrayList<String>()
        var scanned = false
        runWallet({ op, fields ->
            events.add(op)
            if (op == "scanTexRefunds") {
                assertTrue(fields.getBoolean("confirm"))
                scanned = true
            }
            if (op == "proposeTexRefund") {
                assertTrue(fields.getBoolean("confirm"))
                assertEquals("t-refund", fields.getString("recipient"))
                JSONObject().put("proposalId", "shield-id").put("kind", "shielding")
                    .put("sourceAddress", "t-refund").put("recipient", "wallet-address")
                    .put("amountZatoshis", 90_000).put("feeZatoshis", 10_000)
                    .put("sourcePools", JSONArray().put("transparent")).put("destinationPool", "orchard")
                    .put("expiresAt", System.currentTimeMillis() / 1000 + 120)
            } else status().apply {
                if (scanned) put("texRefundHeight", 1_000_010).put("texRefunds", JSONArray()
                    .put(JSONObject().put("address", "t-refund").put("balanceZatoshis", 100_000)))
            }
        }) { c ->
            assertFalse(scanned)
            main { c.scanTexRefunds() }
            await { !c.busy && c.snapshot?.refundScanCurrent == true }
            assertFalse("proposeTexRefund" in events)
            main { c.prepareTexRefund(TexRefund("wrong-source", 100_000)) { fail("Wrong source") } }
            await { !c.busy && c.error != null }
            main { c.prepareTexRefund(c.snapshot!!.texRefunds.single()) {} }
            await { !c.busy && c.review != null }
            assertEquals("t-refund", c.review?.sourceAddress)
            assertEquals(1, events.count { it == "scanTexRefunds" })
            assertEquals(1, events.count { it == "proposeTexRefund" })
            assertFalse("submit" in events)
            assertFalse("setTransparentDiscovery" in events)
        }
    }

    @Test fun ownBonsaiUsesShieldedIronwoodReviewOnlyAndRequiresExplicitConsent() {
        val events = CopyOnWriteArrayList<String>()
        val address = "tutest1local"
        runWallet({ op, fields ->
            events.add(op)
            when (op) {
                "bonsaiStatus" -> JSONObject().put("active", true).put("activationHeight", 4_726_000)
                    .put("pending", JSONObject.NULL)
                "bonsaiScan" -> JSONObject().put("active", true).put("address", address)
                    .put("pending", JSONObject.NULL)
                    .put("totalZatoshis", 0).put("spendableZatoshis", 0).put("height", 4_736_000)
                "parsePaymentRequest" -> parsed(fields).put("bonsaiDestination", true)
                "proposeManual", "proposeManualMax" -> {
                    val maximum = op == "proposeManualMax"
                    assertEquals(address, fields.getString("recipient"))
                    assertTrue(fields.getBoolean("allowTransparent"))
                    assertEquals("shielded", fields.getString("sourcePool"))
                    assertEquals(!maximum, fields.has("amountZatoshis"))
                    transfer(fields).put("sourcePools", JSONArray().put("ironwood"))
                        .put("bonsaiDestination", true).put("sendMax", maximum)
                        .put("changeZatoshis", if (maximum) 0 else 890_000)
                }
                else -> funded().put("ironwoodSpendableZatoshis", 1_000_000)
            }
        }) { c ->
            main {
                assertFalse(c.fundOwnBonsai())
                c.bonsai.scan(true)
            }
            await { !c.busy && c.bonsai.balance != null }
            main {
                assertTrue(c.fundOwnBonsai())
                assertTrue(c.ownBonsaiDraft)
                assertEquals(address, c.recipient)
                assertFalse(c.allowTransparent)
                c.changeAmount("0.001")
                c.prepareSend(false) { fail("missing consent") }
            }
            await { !c.busy && c.error != null }
            assertFalse("proposeManual" in events)
            main { c.allowPublicRecipient(true); c.prepareSend(false) {} }
            await { !c.busy && c.review != null }
            main {
                assertEquals(890_000L, c.review?.shieldedChange)
                assertEquals(10_000L, c.review?.fee)
                assertTrue(c.review!!.bonsaiDestination)
                c.cancelReview()
                c.prepareSend(true) {}
            }
            await { !c.busy && c.review != null }
            main {
                assertEquals(990_000L, c.review?.amount)
                assertEquals(0L, c.review?.shieldedChange)
                c.cancelReview()
                c.changeRecipient("tutest1changed")
                assertFalse(c.ownBonsaiDraft)
                assertFalse(c.allowTransparent)
            }
            assertEquals(1, events.count { it == "bonsaiScan" })
            assertFalse("submit" in events)
            assertFalse("bonsaiReview" in events)
        }
    }

    @Test fun bonsaiRefusesOlderFundsMistakenSourceExternalAndInconsistentReview() {
        val events = CopyOnWriteArrayList<String>()
        runWallet({ op, fields ->
            events.add(op)
            when (op) {
                "parsePaymentRequest" -> parsed(fields).put("bonsaiDestination", true)
                "proposeManual" -> transfer(fields).put("bonsaiDestination", true).put("changeZatoshis", 0)
                else -> funded().put("ironwoodSpendableZatoshis", 1_000_000)
            }
        }) { c ->
            main {
                c.changeRecipient("tutest1example")
                c.changeAmount("0.001")
                c.selectTransparentSource(true)
                c.allowPublicRecipient(true)
                c.prepareSend(false) { fail("legacy input") }
            }
            await { !c.busy && c.error != null }
            assertFalse("proposeManual" in events)
            main {
                c.selectTransparentSource(false)
                c.allowPublicRecipient(true)
                c.prepareSend(false) { fail("mismatched pool") }
            }
            await { !c.busy && c.error != null }
            assertNull(c.review)
            main { c.prefillPayment("tutest1external") }
            await { !c.busy }
            main {
                c.changeAmount("0.001")
                c.allowPublicRecipient(true)
                c.prepareSend(false) { fail("external") }
            }
            await { !c.busy && c.error != null }
            assertEquals(1, events.count { it == "proposeManual" })
            assertFalse("submit" in events)
        }
        runWallet({ op, fields ->
            when (op) {
                "parsePaymentRequest" -> parsed(fields).put("bonsaiDestination", true)
                "proposeManual", "proposeManualMax", "submit" -> throw AssertionError("spent an older pool")
                else -> status().put("ironwoodSpendableZatoshis", 0)
            }
        }) { c ->
            main {
                c.changeRecipient("tutest1example")
                c.allowPublicRecipient(true)
                c.prepareSend(true) { fail("older balance") }
            }
            await { !c.busy && c.error?.contains("Ironwood") == true }
        }
    }
}
