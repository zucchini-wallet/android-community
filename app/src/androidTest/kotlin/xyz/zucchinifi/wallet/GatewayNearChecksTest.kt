package xyz.zucchinifi.wallet

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class GatewayNearChecksTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val catalog = NearCatalog(instrumentation.targetContext.resources.openRawResource(R.raw.intents_assets_v1)
        .bufferedReader().use { it.readText() })
    private fun signedOrder() = instrumentation.context.assets.open("near-signed-funding.json")
        .bufferedReader().use { JSONObject(it.readText()) }

    @Test fun rotatingLoginChallengeMustBeFreshAndWellFormed() {
        val now = 10_000L
        val challenge = gatewayJson("version" to 1, "currentSalt" to "73c0a8b1", "issuedAtEpochSeconds" to now)
        assertEquals("73c0a8b1", NearPrivateSessionChecks.challenge(challenge, now))
        for (bad in listOf("salt", "E110F317", "73c0a8b10", "")) {
            assertTrue(runCatching {
                NearPrivateSessionChecks.challenge(JSONObject(challenge.toString()).put("currentSalt", bad), now)
            }.isFailure)
        }
        assertTrue(runCatching { NearPrivateSessionChecks.challenge(challenge, now + 121) }.isFailure)
        assertTrue(runCatching { NearPrivateSessionChecks.challenge(challenge, now - 31) }.isFailure)
    }

    @Test fun privateAccountBindsIdentityLedgerAndOptionalCompatibilityFields() {
        val owner = "0x" + "1".repeat(40)
        val publicKey = "secp256k1:" + "1".repeat(64)
        val now = 10_000L
        val account = gatewayJson("version" to 1, "identityVersion" to 2, "network" to "mainnet",
            "verifierContract" to "intents.far", "ledger" to "confidential", "accountId" to owner, "publicKey" to publicKey,
            "currentSalt" to "e110f317", "updatedAtEpochSeconds" to now, "balances" to org.json.JSONArray(),
            "pendingOperationId" to JSONObject.NULL)
        fun with(field: String, value: Any) = JSONObject(account.toString()).put(field, value)
        fun accepted(candidate: JSONObject) = NearPrivateSessionChecks.account(candidate, owner, publicKey, now)
        assertTrue(accepted(account))
        assertTrue(accepted(with("blockHeight", 0)))
        assertTrue(accepted(with("authorized", true)))
        assertFalse(accepted(with("authorized", false)))
        listOf("currentSalt" to "73c0a8b1", "blockHeight" to 1, "verifierContract" to "intents.near",
            "ledger" to "public", "accountId" to "0x" + "2".repeat(40), "authorized" to "true",
            "updatedAtEpochSeconds" to now - 121).forEach { (field, value) ->
            assertTrue(field, runCatching { accepted(with(field, value)) }.isFailure)
        }
    }

    // Exercise the same verifier without mutating the production pin, even temporarily.
    // This is the public half of test_manager() in confidential_intents_tests.rs.
    private fun verifyFixture(order: JSONObject, request: JSONObject) {
        val testPin = android.util.Base64.decode("Zs1gi5KLiOUODv6qM/rxxDzv4HKUsLh+n+CrpqPPdjM=", android.util.Base64.NO_WRAP)
        val method = NearChecks::class.java.getDeclaredMethod(
            "verifyWithManager", JSONObject::class.java, JSONObject::class.java,
            NearCatalog::class.java, java.lang.Boolean.TYPE, ByteArray::class.java,
        ).apply { isAccessible = true }
        try {
            method.invoke(NearChecks, order, request, catalog, false, testPin)
        } catch (e: java.lang.reflect.InvocationTargetException) {
            throw e.targetException
        }
    }

    @Test
    fun productionQuoteManagerMatchesReviewedPin() {
        // Compare the decoded public key to the same fingerprint as the Rust vault.
        val field = NearChecks::class.java.getDeclaredField("manager").apply { isAccessible = true }
        val key = field.get(NearChecks) as ByteArray
        assertEquals(32, key.size)
        val digest = java.security.MessageDigest.getInstance("SHA-256").digest(key)
        val fingerprint = digest.joinToString("") { (it.toInt() and 0xff).toString(16).padStart(2, '0') }
        assertEquals("9075f170c5fcadb98311bc754049da6a56cca112f9ac101d738b369822f3c524", fingerprint)
    }

    @Test
    fun verifiesSyntheticSignatureAndRejectsAlteredDepositAndRecipient() {
        val original = signedOrder()
        val request = original.getJSONObject("request")
        assertThrows(IllegalStateException::class.java) { NearChecks.verify(original, request, catalog) }
        verifyFixture(original, request)
        val other = signedOrder()
        other.getJSONObject("quote").put("depositAddress", "different-address")
        assertThrows(IllegalStateException::class.java) { verifyFixture(other, request) }
        val changed = signedOrder()
        changed.getJSONObject("request").put("recipientAddress", "another-recipient")
        assertThrows(IllegalStateException::class.java) { verifyFixture(changed, request) }
        val tampered = signedOrder()
        val quote = tampered.getJSONObject("quote")
        quote.put("providerSignedQuoteJson", quote.getString("providerSignedQuoteJson") + " ")
        assertThrows(IllegalStateException::class.java) { verifyFixture(tampered, request) }
    }
}
