// SPDX-License-Identifier: Apache-2.0
package xyz.zucchinifi.wallet

import android.content.Intent
import android.net.Uri
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class CommunityDistributionTest {
    private val context get() = InstrumentationRegistry.getInstrumentation().targetContext

    @Test fun isolatedFromOfficialRegistrationAndGateway() {
        assertEquals("xyz.zucchinifi.wallet.community.debug", context.packageName)
        fun resolves(scheme: String) = Intent(Intent.ACTION_VIEW, Uri.parse("$scheme://oauth/x"))
            .addCategory(Intent.CATEGORY_BROWSABLE).setPackage(context.packageName)
            .resolveActivity(context.packageManager) != null
        assertFalse(resolves("zucchini"))
        assertFalse(resolves("zucchini.testing"))
        assertTrue(resolves("zucchini.community.testing"))
        val client = GatewayClient(context)
        val error = assertThrows(GatewayFailure::class.java) { client.request("swaps/assets") }
        assertEquals("client_not_allowed", error.code)
    }

    @Test fun bundledLicensesAreAvailableOffline() {
        for (file in listOf("NOTICE", "Apache-2.0.txt", "THIRD_PARTY_NOTICES.txt", "phosphor-icons.txt")) {
            context.assets.open("licenses/$file").use { input -> assertTrue(input.read() != -1) }
        }
        for (language in walletLanguages.keys.filter { it.isNotEmpty() }) {
            assertTrue(translations(context, language).getString("Open source licenses").isNotBlank())
        }
    }
}
