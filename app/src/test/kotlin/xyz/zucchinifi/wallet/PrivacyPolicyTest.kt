package xyz.zucchinifi.wallet

import org.junit.Assert.*
import org.junit.Test

class PrivacyPolicyTest {
    @Test fun opensOnlyThePublicPolicyWithoutWalletData() {
        val destinations = mutableListOf<String>()
        assertTrue(openPrivacyPolicy { destinations.add(it) })
        assertEquals(listOf("https://zucchinifi.xyz/privacy/"), destinations)
    }

    @Test fun unavailableBrowserAllowsFallbackAndRetry() {
        assertFalse(openPrivacyPolicy { throw IllegalArgumentException("Missing browser") })
        assertFalse(openPrivacyPolicy { throw SecurityException("Device policy") })
        assertTrue(openPrivacyPolicy {})
    }
}
