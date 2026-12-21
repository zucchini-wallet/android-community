package xyz.zucchinifi.wallet

import android.os.SystemClock
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.res.painterResource
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

internal enum class BonsaiPane { Balance, Receive, Send, Shield }

@Composable
internal fun BonsaiScreen(c: ZcashWalletController, copy: (String) -> Unit, authorize: (() -> Unit) -> Unit,
                          pane: BonsaiPane, show: (BonsaiPane) -> Unit, onFund: () -> Unit) {
    val wallet = c.bonsai
    val status = wallet.status
    val balance = wallet.balance
    val review = wallet.review
    val ready = c.snapshot?.synced == true && c.snapshot?.uncertainTx == null
    val enabled = ready && !c.busy && c.syncError == null && !c.paused
    LaunchedEffect(wallet) {
        if (wallet.status == null && !c.busy) wallet.load()
    }
    // Preserve a draft across a tip change while the user reviews a new balance.
    // A pending transaction must never leave a duplicate draft to resubmit.
    val pendingId = status?.pending?.txid
    val shield = pane == BonsaiPane.Shield
    var recipient by remember(wallet, pendingId, pane) { mutableStateOf("") }
    var amount by remember(wallet, pendingId, pane) { mutableStateOf("") }
    var maximum by remember(wallet, pendingId, pane) { mutableStateOf(false) }
    if (review != null) {
        BonsaiReview(wallet, review, enabled, !c.busy, copy, authorize)
        return
    }
    ZcashHeading(when {
        pendingId != null && wallet.isShield(pendingId) -> "Shielding"
        shield -> "Shield funds"
        pane == BonsaiPane.Send -> "Send"
        else -> "Bonsai"
    })
    if (pane == BonsaiPane.Balance || balance == null || pane == BonsaiPane.Receive) {
        Text(walletText("Post-quantum signing · Public ZEC"), color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (status == null) {
        if (!c.busy) OutlinedButton(onClick = wallet::load) { Text(walletText("Retry")) }
        return
    }
    val activation = wallet.activationHeight
    val tip = c.snapshot?.tip
    if (activation != null && tip != null && tip < activation) {
        Text(walletText("Bonsai becomes available after NU8 activation."))
        ZcashFact("NU8", activation.toString())
        return
    }
    val pending = status.pending
    val privateReceipt = pending != null && wallet.isShield(pending.txid) && c.hasConfirmedReceipt(pending.txid)
    if (pending != null) {
        Text(walletText(when {
            privateReceipt -> "Confirmed"
            pending.unknown -> "Submission not confirmed"
            else -> "Pending confirmation"
        }),
            style = MaterialTheme.typography.titleMedium)
        if (wallet.isShield(pending.txid)) {
            Text(walletText("Bonsai → Ironwood"), color = MaterialTheme.colorScheme.tertiary)
            AmountLine("Shielded amount", pending.amount.zec())
            if (privateReceipt) Text(walletText("Refresh Bonsai to reconcile the public balance."))
            else if (!pending.unknown) Text(walletText("Your public input is now pending confirmation. The private balance updates when synchronization finds the transaction."))
        } else {
            ZcashFact("Recipient", pending.recipient)
            AmountLine("Amount", pending.amount.zec())
        }
        AmountLine("Network fee", pending.fee.zec())
        ZcashFact("Expiry block", pending.expiryHeight.toString())
        CopyValue("Transaction ID", pending.txid, copy, shorten = true)
        HorizontalDivider()
    } else if (status.confirmedTxid != null && pane == BonsaiPane.Balance && balance == null) {
        CopyValue("Last confirmed transaction", status.confirmedTxid, copy, shorten = true)
    }
    if (!ready || c.syncError != null || c.paused) {
        Text(walletText(if (c.snapshot?.uncertainTx != null) "Pending confirmation" else "Sync before reviewing"))
        c.syncError?.let { ErrorText(it) }
        if (c.paused || c.syncError != null) {
            OutlinedButton(onClick = c::resumeSync) { Text(walletText("Resume synchronization")) }
        }
    }
    if (balance == null) {
        wallet.lastKnown?.takeIf { pending == null }?.let { known ->
            ZcashFact("Last known balance", known.total.zec())
            Text(java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.MEDIUM, java.text.DateFormat.SHORT)
                .format(java.util.Date(known.timestamp)), style = MaterialTheme.typography.bodySmall)
        }
        Text(walletText("Your existing wallet derives the same Bonsai address each time."),
            style = MaterialTheme.typography.titleMedium)
        Text(walletText("This reuses one public address. Anyone can link its payments. Scanning and sending share your Bonsai addresses with the wallet server."))
        var accepted by remember(wallet) { mutableStateOf(false) }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = accepted, onCheckedChange = { accepted = it }, enabled = !c.busy)
            Text(walletText("Allow address reuse and public lookup"), modifier = Modifier.weight(1f))
        }
        Button(onClick = { wallet.scan(accepted) }, enabled = accepted && enabled, modifier = Modifier.fillMaxWidth()) {
            Text(walletText(if (pending == null) "Scan and show address" else "Check payment status"))
        }
        return
    }

    if (pending != null) {
        if (!privateReceipt && pending.unknown && balance.height < pending.expiryHeight) {
            var confirm by remember(pending.txid) { mutableStateOf(false) }
            OutlinedButton(onClick = { confirm = true }, enabled = enabled) { Text(walletText("Retry saved transaction")) }
            if (confirm) AlertDialog(onDismissRequest = { confirm = false },
                title = { Text(walletText("Retry saved transaction")) },
                text = { Text(pending.txid, fontFamily = FontFamily.Monospace) },
                confirmButton = { TextButton(onClick = {
                    confirm = false
                    authorize { wallet.retry(pending.txid) }
                }) { Text(walletText("Retry")) } },
                dismissButton = { TextButton(onClick = { confirm = false }) { Text(walletText("Cancel")) } })
        }
        Button(onClick = { wallet.scan(true) }, enabled = enabled) { Text(walletText("Check payment status")) }
        return
    }

    if (pane == BonsaiPane.Receive) {
        ReceivingCode(balance.address, false, copy)
        Text(walletText("Only send from a wallet that supports Bonsai. Payments to this address are public."))
        TextButton(onClick = { show(BonsaiPane.Balance) }) { Text(walletText("View public balance")) }
        return
    }
    if (pane == BonsaiPane.Balance) {
        Text(balance.total.zec(), style = MaterialTheme.typography.headlineLarge, fontWeight = FontWeight.SemiBold)
        AmountLine("Spendable now", balance.spendable.zec())
        if (balance.total > balance.spendable) AmountLine("Not yet available", (balance.total - balance.spendable).zec())
        val funded = enabled && balance.spendable > 0
        WalletActionRow(listOf(
            WalletAction("Shield funds", R.drawable.ph_shield, funded && wallet.canShield) { show(BonsaiPane.Shield) },
            WalletAction("Send", R.drawable.ph_send, funded) { show(BonsaiPane.Send) },
            WalletAction("Receive", R.drawable.ph_receive, !c.busy) { show(BonsaiPane.Receive) },
            WalletAction("Refresh", R.drawable.ph_refresh, enabled) { wallet.scan(true) }
        ))
        HorizontalDivider()
        BalanceRow(R.drawable.ph_bonsai, "Add from shielded balance", "Ironwood → Bonsai", "",
            MaterialTheme.colorScheme.primary, enabled = enabled, open = onFund)
        CopyValue("Bonsai · PQ", balance.address, copy, shorten = true)
        Text(walletText("Each unspent payment counts once. Change you still own stays in this balance."),
            style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        status.confirmedTxid?.let {
            HorizontalDivider()
            if (wallet.isShield(it)) Text(walletText("Shielding") + " · " + walletText("Confirmed"),
                color = MaterialTheme.colorScheme.tertiary)
            CopyValue("Last confirmed transaction", it, copy, shorten = true)
        }
        return
    }
    if (shield) {
        ShieldRoute(balance.spendable, "Spendable now")
        Text(walletText("Move ZEC to your private balance. Your Bonsai address and this transfer stay public."),
            color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
    } else {
        AmountLine("Bonsai · PQ", balance.spendable.zec())
        OutlinedTextField(recipient, { if (it.length <= 1024) recipient = it.trim() }, enabled = !c.busy,
            label = { Text(walletText("Recipient address")) }, modifier = Modifier.fillMaxWidth(), maxLines = 5)
        ZcashQrAction(enabled = !c.busy) { recipient = it.trim() }
    }
    val parsed = ZcashAmount.parse(amount)
    val high = !maximum && parsed != null && parsed >= balance.spendable
    OutlinedTextField(if (maximum) walletText("Maximum after fees") else amount,
        { if (it.length <= 32) amount = it }, enabled = !c.busy, readOnly = maximum,
        label = { Text(walletText(if (shield) "Amount to shield · ZEC" else "Amount · ZEC")) },
        singleLine = true, modifier = Modifier.fillMaxWidth(), isError = high,
        trailingIcon = {
            TextButton(onClick = { maximum = !maximum }, enabled = !c.busy) {
                Text(if (maximum) walletText("Edit") else "MAX")
            }
        }, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal))
    if (high) ErrorText("Leave room for the network fee or use MAX.")
    else if (maximum) Text(walletText("The exact amount and fee appear before you approve."),
        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    Button(onClick = {
        if (shield) wallet.prepareShield(amount, maximum) else wallet.prepare(recipient, amount, maximum)
    }, modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp),
        enabled = enabled && balance.spendable > 0 &&
            (if (shield) wallet.canShield else recipient.isNotBlank() && recipient.length <= 1024) &&
            (maximum || (parsed != null && !high))) {
        Text(walletText(if (shield) "Review shielding" else "Review transfer"))
    }
    TextButton(enabled = !c.busy, onClick = { show(BonsaiPane.Balance) }, modifier = Modifier.fillMaxWidth()) {
        Text(walletText("Cancel"))
    }
}

@Composable
private fun ShieldRoute(value: Long, caption: String) {
    Surface(modifier = Modifier.fillMaxWidth(), color = MaterialTheme.colorScheme.surfaceContainer,
        shape = RoundedCornerShape(20.dp)) {
        Column(Modifier.padding(18.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(painterResource(R.drawable.ph_shield), null, Modifier.size(19.dp), tint = MaterialTheme.colorScheme.tertiary)
                Text(walletText("Bonsai → Ironwood"), style = MaterialTheme.typography.titleMedium)
            }
            Spacer(Modifier.height(4.dp))
            Text(walletText(caption), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(value.zec(), style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.SemiBold)
        }
    }
}

@Composable
private fun BonsaiReview(wallet: BonsaiWallet, proposal: BonsaiWallet.Review, enabled: Boolean,
                         cancelEnabled: Boolean, copy: (String) -> Unit, authorize: (() -> Unit) -> Unit) {
    var expired by remember(proposal) { mutableStateOf(proposal.expiresAt <= SystemClock.elapsedRealtime()) }
    LaunchedEffect(proposal) {
        delay((proposal.expiresAt - SystemClock.elapsedRealtime()).coerceAtLeast(0))
        expired = true
    }
    val shield = proposal.shielding
    ZcashHeading(if (shield) "Review shielding" else "Review transfer")
    if (shield) {
        ShieldRoute(proposal.amount, "Shielded amount")
        AmountLine("From Bonsai", proposal.debit.zec())
        AmountLine("Network fee", proposal.fee.zec())
        AmountLine("Public change", proposal.change.zec())
        HorizontalDivider()
        AmountLine("Remaining in Bonsai", proposal.remainingPublic.zec())
        CopyValue("Your Unified Address", proposal.recipient, copy, shorten = true)
        Text(walletText("Your public history stays visible. Only the fee reduces your total ZEC."),
            style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    } else {
        ZcashFact("Recipient", proposal.recipient)
        AmountLine("Recipient receives", proposal.amount.zec())
        AmountLine("Network fee", proposal.fee.zec())
        AmountLine("You pay", proposal.debit.zec())
        if (proposal.change > 0) AmountLine("Public change", proposal.change.zec())
        Text(walletText("The source and amount are public. A transparent recipient is also public."))
    }
    if (expired) ErrorText("Review expired. Edit to refresh.")
    Button(enabled = enabled && !expired && (!shield || wallet.canShield),
        modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp),
        onClick = { authorize { wallet.approve(proposal.id) } }) {
        Text(walletText(if (shield) "Approve shielding" else "Approve and send"))
    }
    TextButton(onClick = wallet::cancel, enabled = cancelEnabled, modifier = Modifier.fillMaxWidth()) {
        Text(walletText("Cancel"))
    }
}
