package xyz.zucchinifi.wallet

import android.net.Uri
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class ZcashMerchantPaymentsTest {
    @Test fun incomingRequiresExactTestingMerchantLink() {
        val link = "zucchini.community.testing://merchant?invoice=one.two.three"
        assertEquals("one.two.three", ZcashMerchantPayments.incoming(Uri.parse(link), "zucchini.community.testing"))
        listOf(link.replace("testing", "prod"), link.replace("merchant?", "merchant/path?"),
            link.replace("merchant?", "merchant:80?"), link + "&invoice=another", link + "#fragment",
            link.replace("merchant?", "sender@merchant?")).forEach {
            assertNull(ZcashMerchantPayments.incoming(Uri.parse(it), "zucchini.community.testing"))
        }
    }

    @Test fun journalSurvivesReopenAndPreventsSecondApprovalOrDivergentRegistry() {
        val journal = JSONObject().put("entries", JSONObject())
        val checkpoint = JSONObject().put("registryId", "test").put("sequence", 5).put("digest", "snapshot")
        val verified = JSONObject().put("checkpoint", checkpoint).put("verified", JSONObject().put("validUntil", 101))
        fun record(store: JSONObject, key: String, digest: String, consume: Boolean) =
            ZcashMerchantPayments.recordInJournal(store, verified, key, digest, consume, 100)
        record(journal, "shop/order", "invoice-a", consume = false)
        record(journal, "shop/order", "invoice-a", consume = false)
        assertThrows(IllegalStateException::class.java) { record(journal, "shop/order", "invoice-b", consume = false) }
        val restored = JSONObject(journal.toString())
        record(restored, "shop/order", "invoice-a", consume = true)
        assertThrows(IllegalStateException::class.java) { record(restored, "shop/order", "invoice-a", consume = true) }
        assertThrows(IllegalStateException::class.java) { record(restored, "shop/order", "invoice-a", consume = false) }
        verified.put("checkpoint", JSONObject(checkpoint.toString()).put("digest", "divergent"))
        assertThrows(IllegalStateException::class.java) { record(restored, "new-order", "invoice-b", consume = false) }
    }

    @Test fun publishedProtocolFixtureChecksIssuerExpiryTamperingAndRollback() = runBlocking {
        val runner = InstrumentationRegistry.getInstrumentation()
        val fixture = runner.context.assets.open("merchant-protocol.json").bufferedReader().use { JSONObject(it.readText()) }
        val invoice = fixture.getString("invoiceJws")
        val uri = ZcashMerchantPayments.paymentUri(invoice)
        val address = uri.removePrefix("zcash:").substringBefore('?')
        val input = JSONObject().put("trust", fixture.getJSONObject("trust"))
            .put("now", fixture.getLong("now")).put("invoice", invoice).put("registry", fixture.getString("registryJws")).put("address", address)
        val result = ZcashMerchantVerifier.verify(runner.targetContext, input)
        assertEquals(address, result.getJSONObject("verified").getJSONObject("payment").getString("address"))
        assertEquals("issuer-only", result.getJSONObject("verified").getString("verification"))
        suspend fun rejected(field: String, value: Any) {
            val changed = JSONObject(input.toString()).put(field, value)
            try {
                ZcashMerchantVerifier.verify(runner.targetContext, changed)
                fail("Accepted invalid $field")
            } catch (_: IllegalStateException) { }
        }
        rejected("address", "other")
        rejected("invoice", invoice + "A")
        rejected("registry", fixture.getString("registryJws") + "A")
        rejected("now", fixture.getLong("now") + 86_400L)
        val checkpoint = result.getJSONObject("checkpoint")
        rejected("previous", JSONObject(checkpoint.toString()).put("sequence", checkpoint.getLong("sequence") + 1))
        rejected("previous", JSONObject(checkpoint.toString()).put("digest", "different"))
    }
}
