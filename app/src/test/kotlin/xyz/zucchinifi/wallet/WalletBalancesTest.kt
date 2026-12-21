package xyz.zucchinifi.wallet

import org.junit.Assert.*
import org.junit.Test

class WalletBalancesTest {
    private val snapshot = ZcashSnapshot(
        address = "unified", available = 124_100_000L, total = 124_850_000L, synced = true,
        birthday = 901L, height = 1_002L, tip = 1_002L, receivers = mapOf("transparent" to "legacy"),
        pools = mapOf("transparent" to 1_800_000L, "ironwood" to 92_350_000L,
            "orchard" to 32_500_000L, "sapling" to 0L),
        transparentEnabled = true, transparentSynced = true, transactions = emptyList(),
        uncertainTx = null, publicAccounts = emptyMap(), legacySpendable = 1_200_000L,
        texFundingTx = null, texStage = null, expiredTexTx = null, texRefundHeight = 1_002L,
        texRefunds = listOf(TexRefund("refund", 600_000)), ironwoodSpendable = 91_600_000,
    )
    private val checked = BonsaiWallet.Balance("bonsai", 3_400_000L, 3_000_000L, 1_002L)
    private fun read(s: ZcashSnapshot? = snapshot, b: BonsaiWallet.Balance? = checked,
                     activation: Long? = 1_000L, pending: Boolean = false, interrupted: Boolean = false) =
        WalletBalances.read(s, b, activation, pending, interrupted)

    @Test fun independentBalancesAreCountedExactlyOnce() {
        val view = read()
        assertTrue(view.complete)
        assertEquals(130_050_000L, view.known)
        assertEquals(124_100_000L, view.spendable)
        assertEquals(1_800_000L, view.legacy)
        assertEquals(3_400_000L, view.bonsai)
        assertEquals(130_030_000L, read(snapshot.copy(total = 123_830_000L),
            checked.copy(total = 4_400_000L)).known)
    }

    @Test fun missingChecksAreNotEmptyBalances() {
        assertNull(read(null).known)
        assertNull(read(snapshot.copy(total = null)).known)
        assertNull(read(snapshot.copy(transparentEnabled = false)).legacy)
        assertNull(read(snapshot.copy(transparentSynced = false)).legacy)
        assertNull(read(snapshot.copy(texRefundHeight = 998L)).legacy)
        assertEquals(126_650_000L, read(b = null).known)
        assertFalse(read(b = null).complete)
        assertTrue(read(b = checked.copy(total = 0L, spendable = 0)).complete)
        assertTrue(read(b = null, activation = 1_003L).complete)
        assertFalse(read(b = null, activation = 1_002L).complete)
        assertFalse(read(b = null, activation = null).complete)
    }

    @Test fun staleOrPendingBalancesAreNeverCombined() {
        for (view in listOf(read(snapshot.copy(synced = false)), read(snapshot.copy(height = 999)),
            read(snapshot.copy(uncertainTx = "tx")), read(interrupted = true))) {
            assertFalse(view.complete)
            assertNull(view.spendable)
            assertNull(view.legacy)
            assertNull(view.bonsai)
        }
        assertNull(read(b = checked.copy(height = 999L)).bonsai)
        assertNull(read(b = checked.copy(height = 1_003L)).bonsai)
        assertNull(read(pending = true).bonsai)
        assertFalse(read(snapshot.copy(total = Long.MAX_VALUE)).complete)
        assertNull(read(snapshot.copy(total = -1)).known)
    }

    @Test fun shieldingRequiresMatchingNetworkAndSyncedAccount() {
        val address = "utest1local"
        val local = snapshot.copy(address = address, receivers = mapOf("unified" to address))
        assertNull(local.shieldAccount("mainnet"))
        assertNull(local.shieldAccount("regtest"))
        assertNull(local.copy(address = "utest1other").shieldAccount("testnet"))
        assertNull(local.copy(synced = false).shieldAccount("testnet")?.currentHeight)
        assertNull(local.copy(uncertainTx = "lost").shieldAccount("testnet")?.currentHeight)
        assertNull(local.copy(tip = 1_003).shieldAccount("testnet")?.currentHeight)
        assertEquals(1_002L, local.shieldAccount("testnet")?.currentHeight)
        val main = local.copy(address = "u1main", receivers = mapOf("unified" to "u1main"))
        assertEquals(1_002L, main.shieldAccount("mainnet")?.currentHeight)
        assertNull(main.shieldAccount("testnet"))
    }
}
