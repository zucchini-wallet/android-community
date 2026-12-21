package xyz.zucchinifi.wallet

import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File
import java.util.UUID

/** Opt-in staging quotes only. Never fund or authorize a deposit. */
@LiveGatewayTest
class SwapGatewayProbe {
    @Test fun bothDirectionsAndUnpaidOrderHistory() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("unsignedFunding") == "staging")
        val ctx = InstrumentationRegistry.getInstrumentation().targetContext
        check(ctx.packageName == "xyz.zucchinifi.wallet.community.debug")
        val dir = File(ctx.cacheDir, "swap-test-" + UUID.randomUUID())
        check(dir.mkdir())
        var session: String? = null
        try {
            val wallet = NativeBridge.call("create", gatewayJson("network" to "mainnet",
                "databasePath" to File(dir, "fresh.wallet").absolutePath))
            val id = wallet.text("sessionId")
            session = id
            val ops = GatewayOperations(GatewayClient(ctx), id, "mainnet")
            val account = ZcashSnapshot.read(ops.native("status"), "mainnet")
            val transparent = account.receivers.getValue("transparent")
            val refund = account.publicAccounts.getValue("solana")
            val assets = ops.assets()
            val zec = assets.single { it.id == GatewayOperations.ZEC }
            val sol = assets.single { it.symbol == "SOL" && it.chain == "sol" }
            val outgoing = SwapDraft(zec, sol, "5000000", refund, transparent)
            assertEquals("preview", ops.preview(outgoing).text("mode"))
            val incoming = SwapDraft(sol, zec, "100000000", transparent, refund)
            val preview = ops.preview(incoming)
            assertTrue(ops.history().isEmpty())
            val order = ops.createSwap(incoming, preview, gatewayNow())
            val orderId = order.text("id")
            assertEquals("PENDING_DEPOSIT", ops.refreshSwap(orderId).text("state"))
            assertTrue(ops.history().single().isNull("txid"))
            ops.archive(orderId)
            assertTrue(ops.history().single().getBoolean("archived"))
            ops.restoreSwap(orderId)
            assertFalse(ops.history().single().optBoolean("archived"))
        } catch (e: GatewayFailure) {
            throw AssertionError("Staging returned HTTP " + e.status + " (" + e.code.takeIf { it.matches(Regex("[a-z_0-9]{1,64}")) } + ")", e)
        } finally {
            session?.let { NativeBridge.call("lock", gatewayJson("sessionId" to it)) }
            dir.deleteRecursively()
        }
    }
}
