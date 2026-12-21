package xyz.zucchinifi.wallet

import android.net.Uri
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assume.assumeTrue
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.util.Base64
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class GatewayContractTest {
    @LiveGatewayTest @Test fun androidInstallationCanAuthenticateToStaging() {
        val inst = InstrumentationRegistry.getInstrumentation()
        assumeTrue(InstrumentationRegistry.getArguments().getString("stagingSmoke") == "true")
        assertEquals("xyz.zucchinifi.wallet.community.debug", inst.targetContext.packageName)
        val client = GatewayClient(inst.targetContext)
        val swapAssets = try {
            client.request("swaps/assets")
        } catch (failure: GatewayFailure) {
            val code = failure.code.takeIf { it.matches(Regex("[a-z0-9_]{1,64}")) } ?: "unrecognized"
            throw AssertionError("Staging gateway returned HTTP ${failure.status} ($code)")
        }
        assertEquals("near_one_click", swapAssets.text("provider"))
        assertTrue(swapAssets.objects("assets",128).any { it.text("assetId") == GatewayOperations.ZEC })
    }

    @Test fun installedKeyProvesTheExactAndroidChallenge() {
        val id = "xyz.zucchinifi.wallet.community.debug"
        val version = "0.1.0-alpha.4"
        val challengeId = UUID.randomUUID().toString()
        val nonce = "a".repeat(43)
        val message = "zucchini-gateway-session:v1\nchallenge-id:$challengeId\nchallenge:$nonce\nplatform:android\napp-id:$id\napp-version:$version\nexpires-at:1060"
        val challenge = gatewayJson("challenge" to nonce, "challengeId" to challengeId, "expiresAt" to 1060, "message" to message)
        assertEquals(message, GatewayClient.checkChallenge(challenge, id, version, 1000))
        assertTrue(runCatching { GatewayClient.checkChallenge(challenge, id, version, 1070) }.isFailure)
        assertTrue(runCatching { GatewayClient.checkChallenge(challenge, "xyz.zucchinifi.wallet", version, 1000) }.isFailure)
        val seed = ByteArray(32) { it.toByte() }
        val key = GatewayKeys.publicKey(seed)!!
        val sig = GatewayKeys.sign(seed, message.toByteArray())!!
        assertTrue(GatewayKeys.verify(key, message.toByteArray(), sig))
        assertFalse(GatewayKeys.verify(key, (message+"x").toByteArray(), sig))
    }

    @Test fun aPreviewMustMatchTheReviewedAssetsAmountAndMode() {
        val sol = GatewayAsset("sol", "SOL", "sol", 9, null)
        val zec = GatewayAsset("zec", "ZEC", "zec", 8, null)
        val draft = SwapDraft(sol, zec, GatewayOperations.toAtomic("0.100", 9), "address", "refund")
        assertEquals("100000000", draft.amount)
        assertTrue(runCatching { GatewayOperations.toAtomic("1.0000001", 6) }.isFailure)
        val amounts = gatewayJson("amountInAtomic" to draft.amount, "amountOutAtomic" to "50000", "minimumAmountOutAtomic" to "49000")
        val quote = gatewayJson("provider" to "near_one_click", "integrity" to "provider_signature_verified", "originAsset" to "sol",
            "destinationAsset" to "zec", "mode" to "preview", "providerQuoteId" to "quote", "providerSignature" to "signature", "appFeeBps" to 100, "quote" to amounts)
        GatewayOperations.verifyQuote(quote, draft, "preview")
        for (altered in listOf(draft.copy(amount = "1"), draft.copy(source = zec), draft.copy(destination = sol))) {
            assertTrue(runCatching { GatewayOperations.verifyQuote(quote, altered, "preview") }.isFailure)
        }
        quote.put("orderId", UUID.randomUUID().toString())
        assertTrue(runCatching { GatewayOperations.verifyQuote(quote, draft, "preview") }.isFailure)
    }

    @Test fun buyQuoteChecksTheProcessorTreasuryAndExpiry() {
        val quote = gatewayJson("processorName" to "revolut", "usdcDecimals" to 6, "referrerFeeBps" to 50,
            "referrerFeeRecipient" to "0xfb830ecd5e076848da900c6775067453e21cdbb3",
            "estimatedUsdcAmountAtomic" to "9950000", "grossUsdcAmountAtomic" to "10000000",
            "referrerFeeAmountAtomic" to "50000", "makerOffchainId" to "demo", "zkp2pFeeFormatted" to "0.00",
            "expiresAt" to gatewayNow()+30)
        GatewayPurchases.verifyPeerQuote(quote, "revolut", true)
        assertTrue(runCatching { GatewayPurchases.verifyPeerQuote(quote, "wise", true) }.isFailure)
        quote.put("expiresAt", gatewayNow()-1)
        assertTrue(runCatching { GatewayPurchases.verifyPeerQuote(quote, "revolut", true) }.isFailure)
        quote.put("expiresAt", gatewayNow()+30).put("referrerFeeRecipient","0x" + "0".repeat(40))
        assertTrue(runCatching { GatewayPurchases.verifyPeerQuote(quote, "revolut", true) }.isFailure)
    }

    @Test fun callbackBindsStateSchemeAndSingleCodeToThePendingRequest() {
        val state = Base64.getUrlEncoder().withoutPadding().encodeToString(ByteArray(32))
        val pending = gatewayJson("expiry" to gatewayNow()+60, "state" to state)
        val good = "zucchini.community.testing://oauth/x?state=$state&code=example"
        GatewaySocial.checkCallback(Uri.parse(good), "zucchini.community.testing", pending)
        for (bad in listOf(good.replace("zucchini.community.testing:", "zucchini:"), good.replace("/x?", "/other?"),
            good.replace(state, "wrong"), "$good&code=again", "$good#error")) {
            assertTrue(runCatching { GatewaySocial.checkCallback(Uri.parse(bad), "zucchini.community.testing", pending) }.isFailure)
        }
    }
}
