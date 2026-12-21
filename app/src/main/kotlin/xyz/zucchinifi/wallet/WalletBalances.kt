package xyz.zucchinifi.wallet

/**
 * Presentation only. Spend proposals still use the native engine. Transparent includes
 * the tracked public UTXOs (including tracked exchange refunds), not just spendable ones.
 * The separate Bonsai index must be at the same tip as the private scan.
 */
internal data class WalletBalances(
    val shielded: Long?,
    val spendable: Long?,
    val legacy: Long?,
    val bonsai: Long?,
    val awaitingActivation: Boolean,
    val current: Boolean,
) {
    val known: Long? = shielded?.let { owner ->
        val parts = listOf(owner, legacy ?: 0, bonsai ?: 0)
        if (parts.any { it !in 0L..ZcashAmount.MAX_ZATOSHIS }) null
        else parts.sum().takeIf { it <= ZcashAmount.MAX_ZATOSHIS }
    }
    val complete get() = known != null && current && legacy != null && (awaitingActivation || bonsai != null)

    companion object {
        fun read(
            s: ZcashSnapshot?,
            checked: BonsaiWallet.Balance?,
            activation: Long?,
            bonsaiPending: Boolean,
            interrupted: Boolean,
        ): WalletBalances {
            val tip = s?.tip
            val current = s != null && !interrupted && s.synced && tip != null && tip == s.height &&
                s.uncertainTx == null
            val beforeActivation = activation != null && tip != null && tip < activation
            val legacy = s?.takeIf {
                current && it.transparentEnabled && it.transparentSynced &&
                    (it.texRefunds.isEmpty() || it.refundScanCurrent)
            }?.pools?.get("transparent")
            val bonsai = checked?.takeIf {
                current && !beforeActivation && !bonsaiPending && it.height == tip
            }?.total
            return WalletBalances(s?.total, s?.available?.takeIf { current && s.total != null && it in 0..s.total },
                legacy, bonsai, beforeActivation, current)
        }
    }
}

