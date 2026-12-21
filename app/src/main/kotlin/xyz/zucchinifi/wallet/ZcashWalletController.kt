package xyz.zucchinifi.wallet

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import kotlin.coroutines.coroutineContext

/** One instance per unlocked network session. The activity owns native session open/lock. */
internal class ZcashWalletController(
    private val sessionId: String,
    val network: String,
    private val merchant: ZcashMerchantPayments? = null,
    private val accountAddress: String? = null,
    shieldHistory: BonsaiShieldHistory? = null,
    private val bridge: (String, JSONObject) -> JSONObject = NativeBridge::call,
) {
    private val scope = MainScope()
    private val serial = Mutex()
    private val wakeSync = Channel<Unit>(Channel.CONFLATED)
    @Volatile private var closed = false
    private var externalReview = false
    private var draftVersion = 0
    var invoice by mutableStateOf<ZcashMerchantDraft?>(null)
        private set
    var snapshot by mutableStateOf<ZcashSnapshot?>(null)
        private set
    var syncing by mutableStateOf(false)
        private set
    var paused by mutableStateOf(false)
        private set
    var busy by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var syncError by mutableStateOf<String?>(null)
        private set
    var review by mutableStateOf<ZcashProposal?>(null)
        private set
    var detail by mutableStateOf<ZcashTransaction?>(null)
        private set
    var submitted by mutableStateOf<String?>(null)
        private set
    var recipient by mutableStateOf("")
        private set
    var amount by mutableStateOf("")
        private set
    var memo by mutableStateOf("")
        private set
    var allowTransparent by mutableStateOf(false)
        private set

    var fromTransparent by mutableStateOf(false)
        private set
    var externalRequest by mutableStateOf(false)
        private set

    val bonsai = BonsaiWallet(network, ::call, ::action, shieldHistory, account = {
        snapshot?.takeIf { accountAddress == null || it.address == accountAddress }?.shieldAccount(network)
    }) {
        !closed && !externalReview && !paused && syncError == null && review == null &&
            snapshot?.synced == true && snapshot?.uncertainTx == null
    }

    var amountsHidden by mutableStateOf(false)

    // For session receipts only. An internal move is identified from the locally
    // selected receiver, never inferred from a transaction's balance delta.
    var ownBonsaiDraft by mutableStateOf(false)
        private set
    private val ownMoves = mutableMapOf<String, Long>()
    fun moveAmount(txid: String): Long? = ownMoves[txid]

    fun hasConfirmedReceipt(id: String) = snapshot?.transactions?.any {
        it.id == id && it.status == "confirmed" && it.minedHeight != null
    } == true

    val balances get() = WalletBalances.read(snapshot, bonsai.checked, bonsai.activationHeight,
        bonsai.status?.pending != null, paused || syncError != null)

    init {
        require(network == "mainnet" || network == "testnet")
        scope.launch {
            while (isActive) {
                if (!paused && !busy && review == null && bonsai.review == null && !externalReview) {
                    serial.withLock {
                        if (!paused && !busy && review == null && bonsai.review == null && !externalReview) synchronizeBatch()
                    }
                }
                val interval = if (snapshot?.synced == false && syncError == null && !paused && !busy && review == null && bonsai.review == null && !externalReview) 80L else 10_000L
                withTimeoutOrNull(interval) { wakeSync.receive() }
            }
        }
    }

    private suspend fun call(operation: String, fields: JSONObject = JSONObject()): JSONObject =
        withContext(Dispatchers.IO) {
            ensureActive()
            if (closed) throw CancellationException()
            bridge(operation, fields.put("sessionId", sessionId))
        }

    private fun updateSnapshot(value: ZcashSnapshot) {
        if (snapshot?.address != null && snapshot?.address != value.address) {
            bonsai.clear()
            ownBonsaiDraft = false
            ownMoves.clear()
        }
        if (!value.synced || value.tip != bonsai.checked?.height || value.height != value.tip ||
            value.uncertainTx != null) bonsai.invalidate()
        snapshot = value
        // Details can remain visible through multiple batches while a pending transaction is mined.
        detail?.let { open ->
            value.transactions.firstOrNull { it.id == open.id }?.let { updated ->
                detail = updated.copy(shielding = open.shielding, memos = updated.memos.ifEmpty { open.memos })
            }
        }
    }

    private suspend fun refreshStatus() {
        updateSnapshot(ZcashSnapshot.read(call("status"), network))
    }

    private suspend fun synchronizeBatch() {
        syncing = true
        try {
            if (snapshot == null) {
                refreshStatus()
                bonsai.checkRecovery()
            }
            val result = try {
                call("sync")
            } catch (failure: NativeBridge.Failure) {
                if (failure.code != "chain_reorganized" || paused || busy || externalReview) throw failure
                bonsai.invalidate()
                // The engine has already rewound its persisted checkpoint.
                call("sync")
            }
            updateSnapshot(ZcashSnapshot.read(result, network))
            if (!paused && !busy && !externalReview && snapshot?.synced == true && snapshot?.transparentEnabled == true && snapshot?.transparentSynced == false) {
                updateSnapshot(ZcashSnapshot.read(call("syncTransparent"), network))
            }
            syncError = null
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (failure: Exception) {
            bonsai.invalidate()
            syncError = failure.message ?: "Synchronization could not finish."
        } finally {
            syncing = false
        }
    }

    fun resumeSync() {
        paused = false
        wakeSync.trySend(Unit)
    }

    fun pauseSync() { paused = true; bonsai.invalidate() }

    fun setExternalReviewActive(active: Boolean) {
        if (active == externalReview) return
        externalReview = active
        if (active) cancelReview() else wakeSync.trySend(Unit)
    }

    /** For settings actions that invalidate the current scan, e.g. changing the RPC. */
    fun refresh() { wakeSync.trySend(Unit) }

    private fun action(body: suspend () -> Unit) {
        if (closed || busy) return
        busy = true
        error = null
        scope.launch {
            try {
                serial.withLock {
                    coroutineContext.ensureActive()
                    body()
                }
            } catch (timeout: kotlinx.coroutines.TimeoutCancellationException) {
                error = "The operation timed out. Check Activity before trying again."
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (failure: Exception) {
                error = failure.message ?: "The wallet could not complete this action."
            } finally {
                busy = false
            }
        }
    }

    private fun edit(block: () -> Unit) {
        if (busy || review != null || invoice != null) return
        block()
        submitted = null
        error = null
        draftVersion++
    }

    fun changeRecipient(text: String) = edit {
        ownBonsaiDraft = false
        recipient = text
        if (recipient.trimStart().startsWith("t", ignoreCase = true)) memo = ""
        allowTransparent = false
    }
    fun changeAmount(text: String) = edit { amount = text.take(32) }
    fun changeMemo(text: String) = edit { memo = text.take(512) }
    fun allowPublicRecipient(allow: Boolean) = edit { allowTransparent = allow }

    fun selectTransparentSource(value: Boolean) = edit {
        if (value && (externalReview || externalRequest || snapshot?.transparentReady != true)) return@edit
        fromTransparent = value
        allowTransparent = false
    }

    fun leaveSend() {
        if (externalRequest || invoice != null) clearDraft() else selectTransparentSource(false)
    }

    /** A local, already-discovered receiver only. Starting a draft never queries an RPC. */
    fun fundOwnBonsai(): Boolean {
        if (closed || busy || review != null || bonsai.review != null || externalReview || externalRequest || invoice != null) return false
        val address = bonsai.balance?.address ?: return false
        clearDraft()
        changeRecipient(address)
        ownBonsaiDraft = true
        bonsai.leave()
        return true
    }

    fun prefillPayment(input: String, external: Boolean = true) {
        if (closed || busy || review != null || bonsai.review != null) return
        if (invoice != null) {
            error = "Finish or cancel the current invoice first."
            return
        }
        clearDraft()
        externalRequest = external
        if (input.startsWith("merchant:")) {
            val version = draftVersion
            action {
                check(network == "testnet" && merchant != null) { "Use the testing app with a testnet wallet for this invoice." }
                val compact = input.removePrefix("merchant:")
                val untrustedUri = ZcashMerchantPayments.paymentUri(compact)
                val payment = call("parsePaymentRequest", JSONObject().put("uri", untrustedUri))
                val verified = merchant.reserve(compact, payment)
                if (version != draftVersion) return@action
                recipient = verified.address
                amount = ZcashAmount.format(verified.zatoshis)
                memo = verified.memo
                invoice = verified
            }
        } else {
            recipient = input
            parseInput()
        }
    }

    fun parseInput() {
        val input = recipient.trim()
        val version = draftVersion
        action {
            require(input.length <= 8192)
            val result = call("parsePaymentRequest", JSONObject().put("uri", input))
            if (version != draftVersion) return@action
            ownBonsaiDraft = false
            recipient = result.getString("recipient")
            amount = if (result.isNull("amountZatoshis")) "" else ZcashAmount.format(result.getLong("amountZatoshis"))
            memo = if (result.isNull("memo")) "" else result.getString("memo")
            allowTransparent = false
        }
    }

    fun buildRequest(address: String, amountText: String, requestMemo: String, onReady: (String) -> Unit) = action {
        check(snapshot?.address == address) { "Reload your receiving address." }
        val fields = JSONObject().put("recipient", address).put("memo", requestMemo)
        if (amountText.isNotBlank()) fields.put("amountZatoshis", requireNotNull(ZcashAmount.parse(amountText)) { "Enter a positive ZEC amount." })
        val uri = call("buildPaymentRequest", fields).getString("uri")
        require(uri.startsWith("zcash:"))
        onReady(uri)
    }

    fun setTransparentDiscovery(enabled: Boolean) = action {
        check(review == null && bonsai.review == null && !externalReview)
        if (!enabled) {
            fromTransparent = false
            allowTransparent = false
        }
        updateSnapshot(ZcashSnapshot.read(call("setTransparentDiscovery", JSONObject().put("enabled", enabled)), network))
        wakeSync.trySend(Unit)
    }

    private fun requireReviewable() {
        check(!externalReview && review == null && bonsai.review == null && snapshot?.synced == true) { "Finish syncing before reviewing this payment." }
        check(snapshot?.uncertainTx == null) { "Check the previous transaction in Activity first." }
    }

    fun prepareSend(maximum: Boolean, onReady: () -> Unit) {
        val version = draftVersion
        action {
            requireReviewable()
            val destination = recipient.trim()
            val parsed = call("parsePaymentRequest", JSONObject().put("uri", destination))
            require(!destination.startsWith("zcash:")) { "Open the payment request before reviewing it." }
            val target = parsed.getString("recipient")
            invoice?.let {
                require(!maximum && target == it.address && ZcashAmount.parse(amount) == it.zatoshis && memo == it.memo && !allowTransparent) {
                    "The payment must match the signed merchant invoice."
                }
            }
            val legacy = fromTransparent
            val tex = target.isTexRecipient()
            val bonsaiTarget = parsed.optBoolean("bonsaiDestination")
            val publicTarget = parsed.getBoolean("transparent") || tex || bonsaiTarget
            val manual = legacy || tex || bonsaiTarget
            require(!manual || (invoice == null && !externalRequest)) { "Choose the funding source in Send." }
            if (bonsaiTarget) {
                require(!legacy && memo.isEmpty()) { "Choose shielded funds and remove the memo to pay a Bonsai address." }
                require((snapshot?.ironwoodSpendable ?: 0) > 0) { "Check your spendable Ironwood balance. Move older shielded funds to Ironwood first." }
            }
            require(!legacy || snapshot?.transparentReady == true) { "Enable and sync the public balance before using it." }
            require(!tex || (!maximum && memo.isEmpty())) { "Exchange addresses require an exact amount and no memo." }
            require(!(publicTarget || legacy) || allowTransparent) { "Confirm the public recipient before continuing." }
            require(!publicTarget || memo.isEmpty()) { "Transparent addresses cannot receive a memo." }
            require(memo.toByteArray().size <= 512) { "The memo must fit within 512 bytes." }
            val fields = JSONObject().put("recipient", target).put("memo", memo).put("allowTransparent", allowTransparent)
            val zatoshis = if (maximum) null else requireNotNull(ZcashAmount.parse(amount)) { "Enter a positive ZEC amount with at most eight decimal places." }
            if (zatoshis != null) fields.put("amountZatoshis", zatoshis)
            if (manual) fields.put("sourcePool", if (legacy) "transparent" else "shielded")
            val operation = when {
                manual && maximum -> "proposeManualMax"
                manual -> "proposeManual"
                maximum -> "proposeMax"
                else -> "propose"
            }
            val proposal = ZcashProposal.read(call(operation, fields))
            require(proposal.kind == "transfer" && proposal.recipient == target && (maximum || proposal.amount == zatoshis) && proposal.memo == memo) {
                "The transfer review did not match this payment."
            }
            val expectedSource = if (legacy) snapshot?.receivers?.get("transparent") else null
            require(proposal.bonsaiDestination == bonsaiTarget && (
                !bonsaiTarget || proposal.sendMax == maximum &&
                    proposal.amount + proposal.fee + requireNotNull(proposal.shieldedChange) <= (snapshot?.ironwoodSpendable ?: 0)
            )) { "Review the Bonsai address, amount and fee again." }
            require(proposal.sourceAddress == expectedSource && proposal.sourcePools.isNotEmpty() &&
                proposal.sourcePools.all { if (legacy) it == "transparent" else it in setOf("sapling", "orchard", "ironwood") } &&
                (proposal.firstFee != null) == (tex && !legacy) &&
                (!tex || proposal.destinationPool == "transparent") &&
                (proposal.destinationPool != "transparent" || allowTransparent) &&
                (!legacy || proposal.amount + proposal.fee <= (snapshot?.legacySpendable ?: 0))
            ) { "The transfer review did not match this payment." }
            if (version == draftVersion && !externalReview) {
                review = proposal
                onReady()
            }
        }
    }

    // Only this explicit user action discloses the exchange receiver gap. Never call during background sync.
    fun scanTexRefunds() = action {
        check(!externalReview && review == null && bonsai.review == null && snapshot?.synced == true)
        updateSnapshot(ZcashSnapshot.read(call("scanTexRefunds", JSONObject().put("confirm", true)), network))
    }

    fun prepareTexRefund(refund: TexRefund, onReady: () -> Unit) = preparePoolTransfer(null, onReady, refund)
    fun prepareShield(onReady: () -> Unit) = preparePoolTransfer(null, onReady)
    fun prepareMigration(pool: String, onReady: () -> Unit) = preparePoolTransfer(pool, onReady)

    private fun preparePoolTransfer(pool: String?, onReady: () -> Unit, refund: TexRefund? = null) {
        val version = draftVersion
        action {
            requireReviewable()
            val result = if (refund != null) {
                val funds = requireNotNull(snapshot)
                check(funds.refundScanCurrent && refund in funds.texRefunds) { "Check for exchange refunds again before shielding." }
                call("proposeTexRefund", JSONObject().put("recipient", refund.address).put("confirm", true))
            } else if (pool == null) {
                val funds = requireNotNull(snapshot)
                check(funds.transparentReady) {
                    "Sync your wallet to see the ZEC received."
                }
                call("proposeShielding")
            } else {
                require(pool == "sapling" || pool == "orchard")
                call("proposeMigration", JSONObject().put("sourcePool", pool))
            }
            val proposal = ZcashProposal.read(result)
            require(proposal.recipient == snapshot?.address)
            if (refund != null) require(proposal.sourceAddress == refund.address && proposal.amount + proposal.fee <= refund.balance)
            if (pool == null) require(proposal.kind == "shielding" && proposal.sourcePools == listOf("transparent") && proposal.destinationPool != "transparent")
            else require(proposal.kind == "migration" && proposal.sourcePools == listOf(pool) && proposal.destinationPool == "ironwood")
            if (version == draftVersion && !externalReview) {
                review = proposal
                onReady()
            }
        }
    }

    fun cancelReview() {
        if (invoice != null) clearDraft()
        draftVersion++
        review = null
        error = null
    }

    fun submit(reviewedId: String, onSubmitted: () -> Unit) {
        val proposal = review ?: return
        if (proposal.id != reviewedId || externalReview) return
        action {
            check(review === proposal && !externalReview) { "Review this payment again." }
            // Native submit consumes this proposal id. Never issue a replacement on an exception.
            review = null
            try {
                check(proposal.expiresAt > System.currentTimeMillis() / 1000) { "This review expired. Review the payment again." }
                invoice?.let { draft ->
                    val service = requireNotNull(merchant)
                    service.consume(draft, proposal)
                    check(invoice === draft && !closed && !externalReview) { "The merchant request is no longer active." }
                }
                bonsai.invalidate()
                val result = call("submit", JSONObject().put("proposalId", reviewedId))
                val id = result.getString("txid")
                check(result.getString("status") == "submitted" && isZcashTxId(id)) { "Check the transaction in Activity." }
                if (proposal.firstFee != null) {
                    val funding = result.getString("fundingTxid")
                    check(isZcashTxId(funding) && funding != id) { "Check the transaction in Activity." }
                }
                if (proposal.bonsaiDestination && ownBonsaiDraft) ownMoves[id] = proposal.amount
                clearDraft()
                submitted = id
                onSubmitted()
            } finally {
                refreshStatus()
                // Do not leave a second editable copy after a signed attempt has been journaled.
                if (snapshot?.uncertainTx != null) clearDraft()
                wakeSync.trySend(Unit)
            }
        }
    }

    fun retrySaved(expectedTx: String, expectedFunding: String? = null, onSubmitted: () -> Unit) {
        if (snapshot?.canRetryFromActivity(expectedTx, expectedFunding) != true) return
        action {
            val latest = ZcashSnapshot.read(call("status"), network)
            snapshot = latest
            check(!externalReview && review == null && bonsai.review == null)
            check(latest.canRetryFromActivity(expectedTx, expectedFunding)) { "The saved transaction status changed. Check Activity." }
            try {
                bonsai.invalidate()
                val result = call("retry", JSONObject().put("txid", expectedTx))
                check(result.getString("status") == "submitted" && result.getString("txid") == expectedTx)
                if (expectedFunding != null) check(result.getString("fundingTxid") == expectedFunding)
                clearDraft()
                submitted = expectedTx
                onSubmitted()
            } finally {
                refreshStatus()
                wakeSync.trySend(Unit)
            }
        }
    }

    fun refreshMemos(id: String) = action {
        require(detail?.id == id && isZcashTxId(id))
        call("refreshMemos")
        val refreshed = ZcashTransaction.read(call("transactionDetail", JSONObject().put("txid", id)))
        require(refreshed.id == id)
        detail = refreshed
        refreshStatus()
    }

    fun showTransaction(id: String, onReady: () -> Unit) {
        val version = draftVersion
        action {
            require(isZcashTxId(id))
            val row = ZcashTransaction.read(call("transactionDetail", JSONObject().put("txid", id)))
            require(row.id == id)
            if (version == draftVersion) {
                detail = row
                onReady()
            }
        }
    }

    fun clearDraft() {
        ownBonsaiDraft = false
        invoice = null
        fromTransparent = false
        externalRequest = false
        draftVersion++
        recipient = ""
        amount = ""
        memo = ""
        allowTransparent = false
        review = null
        submitted = null
        error = null
    }

    fun close() {
        closed = true
        scope.cancel()
        bonsai.clear()
        ownMoves.clear()
        clearDraft()
        snapshot = null
        detail = null
        syncError = null
    }
}
