package xyz.zucchinifi.wallet

import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test

/** Opt-in network tests. Generate an ephemeral account, scan, discard it. */
internal annotation class LiveGatewayTest
@LiveGatewayTest
class WalletLiveProbe {
    @Test fun mainnet() = scan("mainnet")
    @Test fun testnet() = scan("testnet")
    @Test fun emptyConfidentialAccountReadsItsUsdPortfolioAndCapabilities() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("stagingSmoke") == "true")
        val session = NativeBridge.call("create", JSONObject().put("network", "mainnet"))
        val id = session.getString("sessionId")
        try {
            val ops = GatewayOperations(GatewayClient(InstrumentationRegistry.getInstrumentation().targetContext), id, "mainnet")
            val portfolio = ops.privateBalances()
            assertTrue(portfolio.assets.isNotEmpty())
            assertTrue(portfolio.balances.isEmpty())
            assertTrue(portfolio.total?.signum() == 0)
            NearPayments(ops).executionAvailable()
        } catch (failure: GatewayFailure) {
            val code = failure.code.takeIf { it.matches(Regex("[a-z0-9_]{1,64}")) } ?: "unrecognized"
            throw AssertionError("Staging portfolio returned HTTP ${failure.status} ($code)", failure)
        } finally { NativeBridge.call("lock", JSONObject().put("sessionId", id)) }
    }

    private fun scan(network: String) {
        assumeTrue(InstrumentationRegistry.getArguments().getString("stagingSmoke") == "true")
        val session = NativeBridge.call("create", JSONObject().put("network",network))
        val fields = JSONObject().put("sessionId",session.getString("sessionId"))
        try {
            val progress = NativeBridge.call("sync",fields)
            val height = progress.getLong("syncedHeight")
            assertTrue(height >= session.getLong("birthdayHeight") && height <= progress.getLong("tipHeight"))
            InstrumentationRegistry.getInstrumentation().sendStatus(2, android.os.Bundle().apply {
                putString("walletNetwork",network); putLong("scanHeight",height); putLong("tipHeight",progress.getLong("tipHeight"))
            })
        } finally { NativeBridge.call("lock",fields) }
    }
}
