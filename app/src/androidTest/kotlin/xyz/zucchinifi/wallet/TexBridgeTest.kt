package xyz.zucchinifi.wallet

import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.UUID
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

/** Offline JNI contract tests with public ZIP 320 address vectors and disposable wallet files. */
class TexBridgeTest {
    @Test fun exchangeRequestsFailClosedBeforeScanOrAuthorization() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val dir = File(context.noBackupFilesDir, "tex-fixture-${UUID.randomUUID()}")
        check(dir.mkdir())
        val main = "tex1s2rt77ggv6q989lr49rkgzmh5slsksa9khdgte"
        val test = "textest1qyqszqgpqyqszqgpqyqszqgpqyqszqgpfcjgfy"
        try {
            for ((network, address, other) in listOf(Triple("testnet", test, main), Triple("mainnet", main, test))) {
                val opened = NativeBridge.call("import", JSONObject()
                    .put("mnemonic", List(11) { "abandon" }.plus("about").joinToString(" "))
                    .put("network", network).put("databasePath", File(dir, "$network.wallet").absolutePath)
                    .put("birthdayHeight", if (network == "testnet") 4_726_001 else 3_685_001))
                fun args() = JSONObject().put("sessionId", opened.getString("sessionId"))
                fun proposal() = args().put("recipient", address).put("amountZatoshis", 50_000)
                    .put("memo", "").put("sourcePool", "shielded").put("allowTransparent", true)
                fun rejects(op: String, fields: JSONObject, code: String) {
                    assertEquals(code, assertThrows(NativeBridge.Failure::class.java) { NativeBridge.call(op, fields) }.code)
                }
                try {
                    val before = NativeBridge.call("status", args())
                    val parsed = NativeBridge.call("parsePaymentRequest", args().put("uri", address))
                    assertEquals(address, parsed.getString("recipient"))
                    assertTrue(parsed.getString("recipient").isTexRecipient())
                    rejects("parsePaymentRequest", args().put("uri", other), "invalid_recipient")
                    rejects("proposeManual", proposal().put("allowTransparent", false), "transparent_disclosure_required")
                    rejects("proposeManual", proposal().put("sourcePool", "transparent")
                        .put("allowTransparent", false), "transparent_disclosure_required")
                    rejects("proposeManual", proposal().put("sourcePool", "auto"), "invalid_context")
                    rejects("proposeManual", proposal().put("contextKind", "swap"), "invalid_context")
                    rejects("proposeManual", proposal().put("memo", "forbidden"), "invalid_request")
                    rejects("proposeManualMax", proposal().apply { remove("amountZatoshis") }, "invalid_request")
                    rejects("proposeManual", proposal(), "sync_required")
                    rejects("scanTexRefunds", args(), "privacy_consent_required")
                    rejects("scanTexRefunds", args().put("confirm", true), "sync_required")
                    val pq = if (network == "mainnet") {
                        "tu1454rwxt5xn65nzj3qfnggw3czjxz3g624emfd7me99pkmt9rdypvhludz9gpdm55eh57sv2xmhu9uk2q9c696xpy"
                    } else {
                        "tutest1fqaahaf63yv5vu3w6kg3jp0u49cq3uhnc0qz98tqr3zal8adanpzgeqqum6907rcn90rnhpwe6gr9tsvnuh2utst"
                    }
                    val pqParsed = NativeBridge.call("parsePaymentRequest", args().put("uri", pq))
                    assertTrue(pqParsed.getBoolean("transparent"))
                    assertTrue(pqParsed.getBoolean("bonsaiDestination"))
                    assertFalse(parsed.getBoolean("bonsaiDestination"))
                    fun toBonsai() = proposal().put("recipient", pq)
                    rejects("proposeManual", toBonsai().put("allowTransparent", false), "transparent_disclosure_required")
                    rejects("proposeManual", toBonsai().put("sourcePool", "transparent"), "invalid_request")
                    rejects("proposeManual", toBonsai().put("memo", "text"), "invalid_request")
                    rejects("proposeManual", toBonsai().put("contextKind", "swap"), "invalid_context")
                    rejects("proposeManual", toBonsai(), "sync_required")
                    rejects("proposeManualMax", toBonsai().apply { remove("amountZatoshis") }, "sync_required")
                    val after = NativeBridge.call("status", args())
                    assertTrue(after.isNull("lastTexFundingTxid"))
                    assertTrue(after.isNull("lastTexStage"))
                    assertTrue(after.isNull("legacySpendableZatoshis"))
                    assertTrue(after.isNull("texRefundHeight"))
                    assertEquals(0, after.getJSONArray("texRefunds").length())
                    for (field in listOf("receivers", "transactions", "transparentDiscovery"))
                        assertEquals(before.get(field).toString(), after.get(field).toString())
                } finally {
                    NativeBridge.call("lock", args())
                }
            }
        } finally {
            dir.deleteRecursively()
        }
    }
}
