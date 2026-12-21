package xyz.zucchinifi.wallet

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.UUID
import java.util.concurrent.Callable
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class GatewayInstallationSessionsTest {
    @Test fun screensAndRestartsShareOneCredentialAndRejectAStale401() {
        val vault = GatewayVault(InstrumentationRegistry.getInstrumentation().targetContext)
        val origin = "fixture/" + UUID.randomUUID()
        val issued = AtomicInteger()
        fun issue() = gatewayJson("token" to "t".repeat(32) + issued.incrementAndGet(), "expires" to gatewayNow() + 900)
        val pool = Executors.newFixedThreadPool(4)
        try {
            val tokens = pool.invokeAll(List(8) { Callable {
                GatewayInstallationSessions(vault, origin).get("1","installation",::issue)
            } }).map { it.get() }
            assertEquals(1, tokens.distinct().size)
            assertEquals(1,issued.get())
            val cache = GatewayInstallationSessions(vault, origin)
            cache.invalidate(tokens.first())
            val renewed = cache.get("1","installation",::issue)
            cache.invalidate(tokens.first())
            assertEquals(renewed,cache.get("1","installation",::issue))
            assertNotEquals(renewed,cache.get("2","installation",::issue))
            assertNotEquals(cache.get("2","installation",::issue),cache.get("2","different-key",::issue))
            assertEquals(4,issued.get())
        } finally {
            pool.shutdownNow()
            vault.delete("session.v1/$origin")
        }
    }
}
