package xyz.zucchinifi.wallet

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.UUID
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class NativeBridgeTest {
    @Test
    fun opensThePriorAndroidAccountAndReopensItsEncryptedDatabase() {
        // Public BIP-39 reference vector. All operations run offline in an isolated directory.
        val phrase = List(11) { "abandon" }.plus("about").joinToString(" ")
        val root = InstrumentationRegistry.getInstrumentation().targetContext.cacheDir
        val directory = File(root, "jni-test-${UUID.randomUUID()}")
        assertTrue(directory.mkdir())
        val db = File(directory, "testnet-0000000000000000.wallet")
        val fields = JSONObject().put("network", "testnet").put("mnemonic", phrase)
            .put("databasePath", db.absolutePath).put("birthdayHeight", 4_465_025)
        var session = JSONObject()
        try {
            val opened = NativeBridge.call("import", fields)
            session.put("sessionId", opened.getString("sessionId"))
            assertEquals(WalletEngine.address(phrase), opened.getString("address"))
            val status = NativeBridge.call("status", session)
            assertEquals("Zakura", status.getString("engine"))
            assertEquals(opened.getString("address"), status.getJSONObject("receivers").getString("unified"))
            assertTrue(status.getJSONObject("publicAccounts").getJSONObject("base").getString("address").startsWith("0x"))
            assertEquals(0, status.getJSONArray("transactions").length())
            val pay = JSONObject().put("sessionId", session.getString("sessionId"))
                .put("amountZatoshis", 123_456).put("memo", "Payment 🥒")
            val uri = NativeBridge.call("buildPaymentRequest", pay).getString("uri")
            val parsed = NativeBridge.call("parsePaymentRequest", JSONObject()
                .put("sessionId", session.getString("sessionId")).put("uri", uri))
            assertEquals("Payment 🥒", parsed.getString("memo"))
            assertEquals(123_456, parsed.getInt("amountZatoshis"))

            NativeBridge.call("lock", session)
            assertEquals("locked", assertThrows(NativeBridge.Failure::class.java) {
                NativeBridge.call("status", session)
            }.code)
            assertTrue(db.length() > 0)
            val again = NativeBridge.call("import", fields.put("birthdayHeight", 280_000))
            session = JSONObject().put("sessionId", again.getString("sessionId"))
            assertEquals(4_465_025, again.getInt("birthdayHeight"))
            assertEquals(opened.getString("address"), again.getString("address"))
            assertTrue(NativeBridge.call("preflightRemoval", session).getBoolean("safeToRemove"))
        } finally {
            if (session.has("sessionId")) NativeBridge.call("lock", session)
            directory.deleteRecursively()
        }
    }
}
