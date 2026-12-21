package xyz.zucchinifi.wallet

import java.util.Locale

internal data class SwapInputs(
    val selected: String? = null,
    val sendZec: Boolean = false,
    val amount: String = "",
    val address: String = "",
) {
    // The external address changes role on reversal and network on an asset change.
    fun reverse() = SwapInputs(selected, !sendZec)
    fun select(id: String) = SwapInputs(id, sendZec)

    fun validAddress() = address.trim().let { text ->
        text.length in 1..2048 && text.all { it.code in 33..126 }
    }

    fun draft(zec: GatewayAsset, external: GatewayAsset, wallet: String, locale: Locale): SwapDraft {
        require(amount.length in 1..160 && wallet.isNotBlank() && validAddress() && zec.id == GatewayOperations.ZEC &&
            external.id != zec.id && (selected == null || selected == external.id))
        val source = if (sendZec) zec else external
        val atomic = GatewayOperations.toAtomic(nearAmount(amount, locale), source.decimals)
        return if (sendZec) SwapDraft(zec, external, atomic, address.trim(), wallet)
            else SwapDraft(external, zec, atomic, wallet, address.trim())
    }
}

internal data class SwapStatus(
    val state: String, val expiry: Long, val submission: String?, val hasTransaction: Boolean,
    val detected: Boolean, val archived: Boolean,
) {
    val unpaid = state == "PENDING_DEPOSIT" && submission == null && !hasTransaction && !detected
    fun canDeposit(now: Long, needsCheck: Boolean) = unpaid && !archived && !needsCheck && now < expiry

    fun label(now: Long): String = when (state) {
        "SUCCESS" -> "Swap completed"
        "FAILED" -> "Swap failed"
        "REFUNDED" -> "Deposit refunded"
        "INCOMPLETE_DEPOSIT" -> "Order is incomplete."
        "KNOWN_DEPOSIT_TX" -> "Deposit detected"
        "PROCESSING" -> "Exchange in progress"
        "PENDING_DEPOSIT" -> when {
            detected -> "Deposit detected"
            submission != null && submission != "submitted" -> "Submission not confirmed"
            hasTransaction || submission != null -> "Submitted · awaiting confirmation"
            expiry <= now -> "Expired"
            else -> "Awaiting deposit"
        }
        else -> "Review the provider status before starting another deposit."
    }
}
