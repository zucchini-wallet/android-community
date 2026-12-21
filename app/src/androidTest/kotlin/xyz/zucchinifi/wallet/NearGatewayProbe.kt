package xyz.zucchinifi.wallet

import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File
import java.util.UUID

/** Disposable staging account only. No spending authorization or deposit is ever made. */
@LiveGatewayTest
class NearGatewayProbe {
    @Test fun previewPayAndConversionWithoutFunds() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("unsignedFunding") == "staging")
        val ctx = InstrumentationRegistry.getInstrumentation().targetContext
        check(ctx.packageName == "xyz.zucchinifi.wallet.community.debug")
        val id = NativeBridge.call("create", gatewayJson("network" to "mainnet")).text("sessionId")
        try {
            val ops = GatewayOperations(GatewayClient(ctx), id, "mainnet")
            val pay = NearPayments(ops)
            val holdings = ops.privateBalances()
            assertTrue(holdings.balances.isEmpty())
            val zec = holdings.assets.single { it.id == GatewayOperations.ZEC }
            val usdc = holdings.assets.single { it.chain == "base" && it.symbol == "USDC" }
            val recipient = ZcashSnapshot.read(ops.native("status"), "mainnet").publicAccounts.getValue("base")
            val send = pay.preview("pay", zec, usdc, "0.05", recipient, false)
            assertEquals(recipient, send.getJSONObject("request").text("recipientAddress"))
            val conversion = pay.preview("pay", usdc, zec, "25", "", true)
            assertEquals(conversion.text("accountId"), conversion.getJSONObject("request").text("recipientAddress"))
            assertEquals("Insufficient balance.", runCatching { pay.reserve(conversion) }.exceptionOrNull()?.message)
            assertTrue(pay.history().isEmpty())
        } finally {
            NativeBridge.call("lock", gatewayJson("sessionId" to id))
        }
    }

    @Test fun previewReserveReopenAndCancelUnsignedFunding() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("unsignedFunding") == "staging")
        val ctx = InstrumentationRegistry.getInstrumentation().targetContext
        check(ctx.packageName == "xyz.zucchinifi.wallet.community.debug")
        val dir = File(ctx.cacheDir, "near-test-" + UUID.randomUUID())
        check(dir.mkdir())
        val db = File(dir,"fresh.wallet")
        val client = GatewayClient(ctx)
        var id: String? = null
        fun lock() {
            id?.let { NativeBridge.call("lock", gatewayJson("sessionId" to it)) }
            id = null
        }
        try {
            val wallet = NativeBridge.call("create", gatewayJson("network" to "mainnet", "databasePath" to db.absolutePath))
            id = wallet.text("sessionId")
            val ops = GatewayOperations(client, id!!, "mainnet")
            val pay = NearPayments(ops)
            assertTrue("Staging confidential execution unavailable", pay.executionAvailable())
            val holdings = ops.privateBalances()
            assertTrue(holdings.balances.isEmpty())
            val zec = holdings.assets.single { it.id == GatewayOperations.ZEC }
            val usdc = holdings.assets.single { it.chain == "base" && it.symbol == "USDC" }
            val preview = pay.preview("fund",zec,usdc,"0.05","",false)
            assertEquals("preview",preview.text("mode"))
            assertTrue(pay.history().isEmpty())
            val reserved = pay.reserve(preview)
            val ref = reserved.text("operationId")
            assertEquals("AWAITING_DEPOSIT",reserved.text("state"))
            assertFalse(pay.hasSignedSubmission(ref))
            lock()
            val restored = NativeBridge.call("import",gatewayJson("network" to "mainnet","databasePath" to db.absolutePath,
                "mnemonic" to wallet.text("mnemonic"),"birthdayHeight" to wallet.getLong("birthdayHeight")))
            id = restored.text("sessionId")
            val reopened = NearPayments(GatewayOperations(client,id!!,"mainnet"))
            val saved = reopened.history().single()
            assertEquals(ref,saved.text("operationId"))
            assertFalse(reopened.hasSignedSubmission(ref))
            val cancelled = reopened.cancelUnsigned(reopened.refresh(saved))
            assertEquals("CANCELLED",cancelled.text("state"))
            assertTrue(cancelled.getJSONObject("evidence").getBoolean("safeToRetry"))
            assertEquals("CANCELLED",reopened.history().single().text("state"))
        } catch (e: GatewayFailure) {
            throw AssertionError("Staging returned HTTP " + e.status + " (" + e.code.takeIf { it.matches(Regex("[a-z_0-9]{1,64}")) } + ")", e)
        } finally {
            lock()
            dir.deleteRecursively()
        }
    }
}
