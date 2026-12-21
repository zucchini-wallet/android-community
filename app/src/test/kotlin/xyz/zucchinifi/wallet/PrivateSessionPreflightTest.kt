package xyz.zucchinifi.wallet

import java.util.concurrent.CancellationException
import org.junit.Assert.*
import org.junit.Test

class PrivateSessionPreflightTest {
    private fun unavailable() = GatewayFailure(503, "intents_rpc_unavailable")

    @Test fun retriesOnlyAcquisitionWithAFreshChallengeAndProof() {
        val events = mutableListOf<String>()
        var attempt = 0
        retryPrivateRead(false) {
            val sid = acquirePrivateSessionId {
                ++attempt
                events += "challenge $attempt"
                events += "proof $attempt"
                if (attempt == 1) throw unavailable()
                "fresh"
            }
            events += "action $sid"
        }
        assertEquals(listOf("challenge 1", "proof 1", "challenge 2", "proof 2", "action fresh"), events)
    }

    @Test fun repeatedOutageStopsAfterOneRetry() {
        var attempts = 0
        val failure = unavailable()
        assertSame(failure, assertThrows(GatewayFailure::class.java) {
            retryPrivateRead(true) {
                acquirePrivateSessionId { ++attempts; throw failure }
            }
        })
        assertEquals(2, attempts)
    }

    @Test fun unrelatedErrorsAndCancellationAreNotRetried() {
        for (failure in listOf(GatewayFailure(502, "intents_rpc_unavailable"),
            GatewayFailure(503, "intents_private_quote_unavailable"),
            GatewayFailure(503, "intents_private_provider_unavailable"),
            CancellationException(), InterruptedException())) {
            var attempts = 0
            val result = runCatching { acquirePrivateSessionId { ++attempts; throw failure } }
            assertSame(failure, result.exceptionOrNull())
            assertEquals(1, attempts)
        }
    }

    @Test fun interruptionStopsBackoffAndPreservesInterruptStatus() {
        var attempts = 0
        try {
            assertThrows(InterruptedException::class.java) {
                acquirePrivateSessionId {
                    ++attempts
                    Thread.currentThread().interrupt()
                    throw unavailable()
                }
            }
            assertTrue(Thread.currentThread().isInterrupted)
            assertEquals(1, attempts)
        } finally {
            Thread.interrupted()
        }
    }

    @Test fun rpcErrorsAfterLoginNeverReplayQuotesOrWrites() {
        for (readOnly in listOf(true, false)) {
            var logins = 0
            var actions = 0
            val failure = unavailable()
            val result = runCatching {
                retryPrivateRead<Unit>(readOnly) {
                    acquirePrivateSessionId { ++logins; "session" }
                    ++actions
                    throw failure
                }
            }
            assertSame(failure, result.exceptionOrNull())
            assertEquals(1, logins)
            assertEquals(1, actions)
        }
    }
}
