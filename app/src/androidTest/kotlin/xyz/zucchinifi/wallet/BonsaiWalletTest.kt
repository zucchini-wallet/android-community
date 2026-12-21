package xyz.zucchinifi.wallet

import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.json.JSONArray
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.util.UUID

class BonsaiWalletTest {
    private val txid = "a9".repeat(32)
    private val recipient = "utest1mock"
    private val calls = mutableListOf<String>()
    private var active = false
    private var pending: String? = null
    private var confirmed: String? = null
    private var ready = true
    private var lostResponse = false
    private var outputAddress = "tutest1mock"
    private var requestedRecipient: String? = null
    private var expires = 120
    private var reviewHeight = 4_760_001
    private var owner = recipient
    private var currentOwner = recipient
    private var currentHeight = 4_760_000
    private var signedRecipient = recipient
    private var changeOverride: Int? = null
    private var feeOverride: Int? = null

    private fun status() = JSONObject().put("active", active)
        .put("pending", pending?.let {
            JSONObject().put("txid", txid).put("recipient", signedRecipient).put("status", it)
                .put("amountZatoshis", 100_000).put("feeZatoshis", 10_000).put("expiryHeight", 4_760_010)
        } ?: JSONObject.NULL)
        .put("lastConfirmedTxid", confirmed ?: JSONObject.NULL)

    private fun call(method: String, fields: JSONObject): JSONObject {
        calls.add(method)
        when (method) {
            "bonsaiStatus" -> return status().put("activationHeight", 4_726_000)
            "status" -> return JSONObject().put("network", "testnet").put("address", currentOwner)
                .put("receivers", JSONObject().put("unified", currentOwner)).put("birthdayHeight", 4_726_000)
                .put("synchronized", true).put("syncedHeight", currentHeight).put("tipHeight", currentHeight)
                .put("perPoolZatoshis", JSONObject()).put("publicAccounts", JSONObject())
                .put("transactions", JSONArray())
                .put("transparentDiscovery", JSONObject().put("enabled", false).put("synchronized", false))
            "bonsaiCancel" -> {
                assertEquals("id", fields.getString("proposalId"))
                return JSONObject().put("cancelled", true)
            }
        }
        assertTrue(fields.getBoolean("allowTransparent"))
        if (method != "bonsaiReview") assertTrue(fields.getBoolean("confirm"))
        return when (method) {
            "bonsaiScan" -> {
                active = true
                status().put("address", outputAddress).put("totalZatoshis", 150_000)
                    .put("spendableZatoshis", 120_000).put("height", 4_760_000)
            }
            "bonsaiReview" -> {
                val maximum = fields.has("value")
                if (maximum) {
                    assertEquals("max", fields.getString("value"))
                    assertFalse(fields.has("amountZatoshis"))
                } else assertEquals(100_000, fields.getInt("amountZatoshis"))
                JSONObject().put("proposalId", "id").put("recipient", requestedRecipient ?: fields.getString("recipient"))
                    .put("amountZatoshis", if (maximum) 110_000 else 100_000)
                    .put("feeZatoshis", feeOverride ?: 10_000).put("changeZatoshis", changeOverride ?: if (maximum) 0 else 10_000)
                    .put("targetHeight", reviewHeight)
                    .put("expiresInSeconds", expires)
            }
            "bonsaiApprove" -> {
                assertEquals("id", fields.getString("proposalId"))
                pending = if (lostResponse) "unknown" else "submitted"
                if (lostResponse) error("interrupted")
                status()
            }
            "bonsaiRetry" -> {
                assertEquals(txid, fields.getString("txid"))
                assertFalse(fields.has("proposalId"))
                pending = "submitted"
                status()
            }
            else -> error("Unexpected operation")
        }
    }

    private fun account() = BonsaiWallet("testnet", { op, args -> call(op, args) }, { runBlocking { it() } }) { ready }

    @Test fun localReadNeverScansAndFailedScansDoNotShowStaleAddresses() {
        val wallet = account()
        wallet.load()
        assertEquals(4_726_000L, wallet.activationHeight)
        assertNull(wallet.balance)
        assertThrows(IllegalStateException::class.java) { wallet.scan(false) }
        assertEquals(listOf("bonsaiStatus"), calls)
        wallet.scan(true)
        assertEquals(120_000L, wallet.balance?.spendable)
        assertEquals(150_000L, wallet.balance?.total)
        outputAddress = "tu1wrongnetwork"
        assertThrows(IllegalArgumentException::class.java) { wallet.scan(true) }
        assertNull(wallet.balance)
        assertNull(wallet.checked)
        assertEquals(150_000L, wallet.lastKnown?.total)
        wallet.clear()
        assertNull(wallet.status)
        assertNull(wallet.lastKnown)
    }

    @Test fun checkedBalanceReopensOnlyAtTheVerifiedTipAndNeverQueriesOnNavigation() {
        val wallet = account()
        wallet.load()
        wallet.scan(true)
        wallet.leave()
        assertNull(wallet.balance)
        assertEquals(150_000L, wallet.checked?.total)
        wallet.reopen(4_760_001L)
        assertNull(wallet.balance)
        wallet.reopen(4_760_000L)
        assertEquals(150_000L, wallet.balance?.total)
        wallet.invalidate()
        assertNull(wallet.checked)
        assertNull(wallet.balance)
        assertNotNull(wallet.lastKnown)
        wallet.clear()
        assertNull(wallet.lastKnown)
        assertEquals(listOf("bonsaiStatus", "bonsaiScan"), calls)
    }

    @Test fun recipientAndProposalAreBoundAndApprovalIsNeverImplicit() {
        val wallet = account()
        wallet.scan(true)
        requestedRecipient = "utest1other"
        assertThrows(IllegalStateException::class.java) { wallet.prepare(recipient, "0.001", false) }
        assertNull(wallet.review)
        requestedRecipient = null
        wallet.prepare(recipient, "0.001", false)
        assertEquals(10_000L, wallet.review?.fee)
        assertEquals(10_000L, wallet.review?.change)
        wallet.approve("other")
        wallet.cancel()
        assertEquals("bonsaiCancel", calls.last())
        wallet.approve("id")
        assertFalse("bonsaiApprove" in calls)
        wallet.prepare(recipient, "", true)
        assertEquals(110_000L, wallet.review?.amount)
        wallet.approve("id")
        wallet.approve("id")
        assertEquals(1, calls.count { it == "bonsaiApprove" })
        assertEquals(false, wallet.status?.pending?.unknown)
    }

    @Test fun anInterruptedApprovalRequiresScanAndOnlyTheSavedTransactionCanBeRetried() {
        val wallet = account()
        wallet.scan(true)
        wallet.prepare(recipient, "0.001", false)
        lostResponse = true
        assertThrows(IllegalStateException::class.java) { wallet.approve("id") }
        assertEquals(true, wallet.status?.pending?.unknown)
        assertNull(wallet.review)
        assertNull(wallet.balance)
        wallet.retry(txid)
        val reopened = account()
        runBlocking { reopened.checkRecovery() }
        assertEquals(txid, reopened.status?.pending?.txid)
        assertNull(reopened.balance)
        reopened.retry(txid)
        assertFalse("bonsaiRetry" in calls)
        reopened.scan(true)
        assertThrows(IllegalStateException::class.java) { reopened.prepare(recipient, "", true) }
        reopened.retry("12".repeat(32))
        assertFalse("bonsaiRetry" in calls)
        reopened.retry(txid)
        reopened.retry(txid)
        assertEquals(1, calls.count { it == "bonsaiRetry" })
        assertEquals(1, calls.count { it == "bonsaiApprove" })
        pending = null
        confirmed = txid
        reopened.scan(true)
        assertNull(reopened.status?.pending)
        assertEquals(txid, reopened.status?.confirmedTxid)
        reopened.leave()
        assertNull(reopened.balance)
        assertEquals(txid, reopened.status?.confirmedTxid)
        reopened.clear()
        assertNull(reopened.status)
    }

    @Test fun expiredOrInterruptedReviewsCannotBeSigned() {
        val wallet = account()
        wallet.scan(true)
        expires = 0
        wallet.prepare(recipient, "", true)
        assertThrows(IllegalStateException::class.java) { wallet.approve("id") }
        expires = 120
        wallet.prepare(recipient, "0.001", false)
        ready = false
        assertThrows(IllegalStateException::class.java) { wallet.approve("id") }
        wallet.clear()
        ready = true
        wallet.approve("id")
        assertFalse("bonsaiApprove" in calls)
    }

    private fun owned(history: BonsaiShieldHistory? = null) =
        BonsaiWallet("testnet", { op, args -> call(op, args) }, { runBlocking { it() } }, history,
            { BonsaiWallet.Account(owner, 4_760_000L) }) { ready }

    @Test fun shieldingUsesOnlyTheCurrentWalletAndRequiresExplicitApprovalForExactAndMax() {
        val w = owned()
        w.load()
        assertFalse(w.canShield)
        w.scan(true)
        assertTrue(w.canShield)
        w.prepareShield("0.001", false)
        val p = requireNotNull(w.review)
        assertTrue(p.shielding)
        assertEquals(recipient, p.recipient)
        assertEquals(100_000L, p.amount)
        assertEquals(10_000L, p.change)
        assertEquals(10_000L, p.fee)
        assertEquals(110_000L, p.debit)
        assertEquals(40_000L, p.remainingPublic)
        w.cancel()
        w.approve(p.id)
        assertFalse(calls.contains("bonsaiApprove"))
        w.prepareShield("", true)
        assertEquals(110_000L, w.review?.amount)
        assertEquals(0L, w.review?.change)
        assertEquals(30_000L, w.review?.remainingPublic)
        assertFalse(calls.contains("bonsaiApprove"))
        w.approve("id")
        assertEquals(listOf("status", "bonsaiApprove"), calls.takeLast(2))
        assertTrue(w.isShield(txid))
        w.approve("id")
        assertEquals(1, calls.count { it == "bonsaiApprove" })
    }

    @Test fun wrongAccountTipDestinationOrFeeNeverReachSigning() {
        val w = owned()
        w.load()
        w.scan(true)
        owner = "u1differentnetwork"
        assertFalse(w.canShield)
        assertThrows(IllegalStateException::class.java) { w.prepareShield("", true) }
        owner = recipient
        assertThrows(IllegalArgumentException::class.java) { w.prepareShield("0.0012", false) }
        assertThrows(IllegalArgumentException::class.java) { w.prepareShield("0", false) }
        assertFalse("bonsaiReview" in calls)
        requestedRecipient = "utest1other"
        assertThrows(IllegalStateException::class.java) { w.prepareShield("", true) }
        requestedRecipient = null
        reviewHeight++
        assertThrows(IllegalStateException::class.java) { w.prepareShield("", true) }
        reviewHeight--
        feeOverride = 20_000
        assertThrows(IllegalStateException::class.java) { w.prepareShield("0.001", false) }
        feeOverride = null
        changeOverride = 1
        assertThrows(IllegalStateException::class.java) { w.prepareShield("", true) }
        changeOverride = null
        w.prepareShield("0.001", false)
        currentOwner = "utest1other"
        assertThrows(IllegalStateException::class.java) { w.approve("id") }
        currentOwner = recipient
        currentHeight++
        assertThrows(IllegalStateException::class.java) { w.approve("id") }
        currentHeight--
        owner = "utest1other"
        assertThrows(IllegalStateException::class.java) { w.approve("id") }
        w.cancel()
        assertFalse("bonsaiApprove" in calls)
    }

    @Test fun labelsSurviveRestartWithoutAddressLookupsAndStayWithinOneNetwork() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val fingerprint = "fixture-" + UUID.randomUUID()
        val index = BonsaiShieldHistory(context, "testnet", fingerprint)
        val other = BonsaiShieldHistory(context, "mainnet", fingerprint)
        try {
            val wallet = owned(index)
            wallet.load()
            wallet.scan(true)
            wallet.prepareShield("0.001", false)
            lostResponse = true
            assertThrows(IllegalStateException::class.java) { wallet.approve("id") }
            assertTrue(wallet.isShield(txid))
            wallet.clear()
            assertFalse(wallet.isShield(txid))
            pending = null
            confirmed = txid
            val reopened = owned(BonsaiShieldHistory(context, "testnet", fingerprint))
            calls.clear()
            runBlocking { reopened.checkRecovery() }
            assertEquals(listOf("bonsaiStatus"), calls)
            assertTrue(reopened.isShield(txid))
            assertTrue(runBlocking { other.load() }.isEmpty())
            index.clear()
            val unverified = owned(index)
            runBlocking { unverified.checkRecovery() }
            assertFalse(unverified.isShield(txid))
            pending = "submitted"
            signedRecipient = "utest1someoneelse"
            runBlocking { unverified.checkRecovery() }
            assertFalse(unverified.isShield(txid))
            assertTrue(runBlocking { index.load() }.isEmpty())
        } finally { index.clear(); other.clear() }
    }

    @Test fun nativeBridgeRejectsUnconsentedQueriesAndInvalidSessionsOnBothNetworks() {
        val root = InstrumentationRegistry.getInstrumentation().targetContext.cacheDir
        val dir = File(root, "bonsai-qa-${UUID.randomUUID()}")
        check(dir.mkdir())
        try {
            for (network in listOf("testnet", "mainnet")) {
                val session = NativeBridge.call("import", JSONObject()
                    .put("mnemonic", List(11) { "abandon" }.plus("about").joinToString(" "))
                    .put("network", network).put("databasePath", File(dir, "$network.wallet").absolutePath)
                    .put("birthdayHeight", if (network == "testnet") 4_726_001 else 3_685_001))
                val fields = JSONObject().put("sessionId", session.getString("sessionId"))
                try {
                    val old = NativeBridge.call("status", fields)
                    val local = NativeBridge.call("bonsaiStatus", fields)
                    assertFalse(local.getBoolean("active"))
                    assertEquals(if (network == "mainnet") 3_685_000 else 4_726_000, local.getInt("activationHeight"))
                    assertFalse(local.has("address"))
                    assertTrue(local.isNull("pending"))
                    for (allow in listOf(false, true)) {
                        val args = JSONObject(fields.toString()).put("allowTransparent", allow).put("confirm", !allow)
                        assertEquals("bonsai_consent", assertThrows(NativeBridge.Failure::class.java) {
                            NativeBridge.call("bonsaiScan", args)
                        }.code)
                    }
                    assertEquals(old.getJSONObject("receivers").toString(),
                        NativeBridge.call("status", fields).getJSONObject("receivers").toString())
                    assertFalse(NativeBridge.call("bonsaiStatus", fields).getBoolean("active"))
                } finally {
                    NativeBridge.call("lock", fields)
                }
                assertEquals("locked", assertThrows(NativeBridge.Failure::class.java) {
                    NativeBridge.call("bonsaiStatus", fields)
                }.code)
            }
        } finally {
            dir.deleteRecursively()
        }
    }
}
