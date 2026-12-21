package xyz.zucchinifi.wallet

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

@Composable
internal fun ZcashWalletScreen(
    controller: ZcashWalletController, section: ZcashSection, navigate: (ZcashSection) -> Unit,
    onCopy: (String) -> Unit, authorize: ((() -> Unit) -> Unit),
    accountSwitcher: @Composable () -> Unit, homeActionsEnabled: Boolean, onSwap: () -> Unit, onBuy: () -> Unit,
) {
    val c = controller
    val s = c.snapshot
    var reviewOrigin by remember(c) { mutableStateOf(ZcashSection.Send) }
    var bonsaiOrigin by remember(c) { mutableStateOf(ZcashSection.Home) }
    var bonsaiPane by remember(c, c.bonsai.status?.pending?.txid) { mutableStateOf(BonsaiPane.Balance) }
    var balanceOrigin by remember(c) { mutableStateOf(ZcashSection.Home) }
    var receiveOrigin by remember(c) { mutableStateOf(ZcashSection.Home) }
    fun open(target: ZcashSection) {
        if (target == ZcashSection.Bonsai) {
            bonsaiOrigin = section
            bonsaiPane = if (section == ZcashSection.Receive) BonsaiPane.Receive else BonsaiPane.Balance
            c.bonsai.reopen(s?.tip)
        }
        if (target == ZcashSection.Shielded || target == ZcashSection.PublicFunds) {
            balanceOrigin = if (section == ZcashSection.Assets) section else ZcashSection.Home
        }
        if (target == ZcashSection.Receive && section != ZcashSection.Bonsai) {
            receiveOrigin = section
        }
        if (section == ZcashSection.Send) c.leaveSend()
        if (section == ZcashSection.Home && target == ZcashSection.Send) c.selectTransparentSource(false)
        c.cancelReview()
        navigate(target)
    }
    fun back() {
        if (c.busy && (section == ZcashSection.Review || section == ZcashSection.Bonsai)) return
        if (section == ZcashSection.Bonsai) {
            if (c.bonsai.review != null) return c.bonsai.cancel()
            if (bonsaiPane != BonsaiPane.Balance && c.bonsai.status?.pending == null &&
                !(bonsaiPane == BonsaiPane.Receive && bonsaiOrigin == ZcashSection.Receive)) {
                bonsaiPane = BonsaiPane.Balance
                return
            }
            c.bonsai.leave()
        }
        val destination = when (section) {
            ZcashSection.Review -> reviewOrigin
            ZcashSection.Bonsai -> bonsaiOrigin
            ZcashSection.PublicFunds, ZcashSection.Shielded -> balanceOrigin
            ZcashSection.Receive -> receiveOrigin
            ZcashSection.TxDetail -> ZcashSection.Activity
            else -> ZcashSection.Home
        }
        open(destination)
    }
    BackHandler(enabled = section != ZcashSection.Home) { back() }
    key(c, section) {
        val scroll = rememberScrollState()
        if (section == ZcashSection.Bonsai) {
            LaunchedEffect(bonsaiPane, c.bonsai.review?.id, c.bonsai.status?.pending?.txid) { scroll.scrollTo(0) }
        }
        Column(Modifier.fillMaxWidth().verticalScroll(scroll).padding(horizontal = 20.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (section != ZcashSection.Home) TextButton(enabled = !((section == ZcashSection.Review || section == ZcashSection.Bonsai) && c.busy), onClick = ::back) { Text(walletText("Back")) }
            when (section) {
                ZcashSection.Home -> {
                    accountSwitcher()
                    WalletHero(c) { open(ZcashSection.Assets) }
                    WalletActions(enabled = homeActionsEnabled, send = { open(ZcashSection.Send) },
                        receive = { open(ZcashSection.Receive) }, swap = onSwap, buy = onBuy)
                    Column {
                        WalletRow("Balances", walletText("Addresses")) { open(ZcashSection.Receive) }
                        BalanceList(c, true, ::open)
                    }
                    WalletRow("Recent activity", walletText("View all")) { open(ZcashSection.Activity) }
                    RecoveryRow(c, authorize, onCopy, { open(ZcashSection.PublicFunds) }) { open(ZcashSection.Activity) }
                    BonsaiActivity(c, includeConfirmed = false) { open(ZcashSection.Bonsai) }
                    if (s != null) Transactions(c, s.transactions.take(3), c.amountsHidden) { navigate(ZcashSection.TxDetail) }
                }
                ZcashSection.Send -> {
                    ZcashHeading("Send")
                    SendForm(c, openBonsai = { open(ZcashSection.Bonsai) }, openAssets = { open(ZcashSection.Shielded) }) {
                        reviewOrigin = ZcashSection.Send
                        navigate(ZcashSection.Review)
                    }
                }
                ZcashSection.Receive -> ReceiveFunds(c, onCopy, receiveOrigin == ZcashSection.PublicFunds) {
                    open(ZcashSection.Bonsai)
                }
                ZcashSection.Assets -> ZecSummary(c, ::open)
                ZcashSection.Shielded -> ShieldedDetails(c, ::open) {
                    reviewOrigin = ZcashSection.Shielded
                    navigate(ZcashSection.Review)
                }
                ZcashSection.Bonsai -> BonsaiScreen(c, onCopy, authorize, bonsaiPane, { bonsaiPane = it }) {
                    if (c.fundOwnBonsai()) open(ZcashSection.Send)
                }
                ZcashSection.PublicFunds -> {
                    ZcashHeading("Public Zcash")
                    if (s != null) PublicFunds(c, s, ::open) {
                        reviewOrigin = ZcashSection.PublicFunds
                        navigate(ZcashSection.Review)
                    }
                    if (c.paused || c.syncError != null) {
                        c.syncError?.let { ErrorText(it) }
                        OutlinedButton(onClick = c::resumeSync) { Text(walletText("Resume synchronization")) }
                    }
                }
                ZcashSection.Activity -> {
                    ZcashHeading("Activity")
                    c.submitted?.takeUnless { id -> s?.transactions?.any { it.id == id } == true }?.let {
                        Text(walletText("Submitted · awaiting confirmation"))
                        CopyValue("Transaction ID", it, onCopy, shorten = true)
                    }
                    RecoveryRow(c, authorize, onCopy, { open(ZcashSection.PublicFunds) }) { navigate(ZcashSection.Activity) }
                    BonsaiActivity(c, includeConfirmed = true) { open(ZcashSection.Bonsai) }
                    if (s != null) Transactions(c, s.transactions) { navigate(ZcashSection.TxDetail) }
                }
                ZcashSection.TxDetail -> {
                    ZcashHeading("Transaction receipt")
                    c.detail?.let { row ->
                        val move = c.moveAmount(row.id)
                        if (c.bonsai.isShield(row.id)) {
                            Text(walletText("Shielding"), style = MaterialTheme.typography.titleLarge)
                            Text(walletText("Bonsai → Ironwood"), color = MaterialTheme.colorScheme.tertiary)
                            ZcashFact("Shielded amount", row.amount?.takeIf { it > 0 }.zec())
                            if (row.status == "confirmed") Text(walletText("Only the network fee reduces your total ZEC."))
                            TextButton(onClick = { open(ZcashSection.Bonsai) }, enabled = !c.busy) {
                                Text(walletText("View public balance"))
                            }
                        } else if (move != null) {
                            ZcashFact("Ironwood → Bonsai", move.zec())
                            if (row.status == "confirmed") Text(walletText("Only the network fee reduces your total ZEC."))
                            TextButton(onClick = { open(ZcashSection.Bonsai) }, enabled = !c.busy) {
                                Text(walletText("View public balance"))
                            }
                        } else ZcashFact("Amount", row.amount.zec())
                        ZcashFact("Network fee", row.fee.zec())
                        ZcashFact("Status", transactionStatus(row.status))
                        row.minedHeight?.let { ZcashFact("Block height", it.toString()) }
                        if (row.shielding && !c.bonsai.isShield(row.id)) Text(walletText("Shielding"))
                        row.memos.forEach { ZcashFact("Memo", it) }
                        CopyValue("Transaction ID", row.id, onCopy)
                        val handler = LocalUriHandler.current
                        var explorerFailed by remember(row.id) { mutableStateOf(false) }
                        OutlinedButton(onClick = {
                            val host = if (c.network == "testnet") "testnet.cipherscan.app" else "cipherscan.app"
                            explorerFailed = runCatching { handler.openUri("https://$host/tx/${row.id}") }.isFailure
                        }) { Text(walletText("View transaction") + " ↗") }
                        if (explorerFailed) ErrorText("Could not open the block explorer.")
                        OutlinedButton(onClick = { c.refreshMemos(row.id) }, enabled = !c.busy) { Text(walletText("Load memos")) }
                    }
                }
                ZcashSection.Review -> PaymentReview(c, authorize, ::back) { navigate(ZcashSection.Activity) }
            }
            if (s == null) Text(walletText("Loading your wallet…"))
            if (c.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            c.error?.let { ErrorText(it) }
            Spacer(Modifier.height(8.dp))
        }
    }
}

@Composable
private fun WalletActions(enabled: Boolean, send: () -> Unit, receive: () -> Unit, swap: () -> Unit, buy: () -> Unit) {
    WalletActionRow(listOf(
        WalletAction("Send", R.drawable.ph_send, enabled, send),
        WalletAction("Receive", R.drawable.ph_receive, enabled, receive),
        WalletAction("Swap", R.drawable.ph_swap, enabled, swap),
        WalletAction("Buy", R.drawable.ph_buy, enabled, buy)))
}

internal data class WalletAction(val label: String, val glyph: Int, val enabled: Boolean, val action: () -> Unit)

@Composable
internal fun WalletActionRow(actions: List<WalletAction>) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val columns = if (maxWidth < 284.dp || LocalDensity.current.fontScale >= 1.45f) 2 else 4
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            actions.chunked(columns).forEach { group ->
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    group.forEach { (label, glyph, enabled, action) ->
                        Column(Modifier.weight(1f).clip(RoundedCornerShape(16.dp))
                            .clickable(enabled = enabled, role = Role.Button, onClick = action).padding(vertical = 4.dp),
                            horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(7.dp)) {
                            val primary = label == actions.first().label && enabled
                            Box(Modifier.size(48.dp).background(if (primary) MaterialTheme.colorScheme.primary
                                else MaterialTheme.colorScheme.surfaceContainerHigh, CircleShape), contentAlignment = Alignment.Center) {
                                Icon(painterResource(glyph), null, Modifier.size(24.dp),
                                    tint = if (primary) MaterialTheme.colorScheme.onPrimary
                                        else MaterialTheme.colorScheme.primary.copy(alpha = if (enabled) 1f else .4f))
                            }
                            Text(walletText(label), style = MaterialTheme.typography.labelLarge, textAlign = TextAlign.Center,
                                color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (enabled) 1f else .4f))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun DiscoverySwitch(c: ZcashWalletController, s: ZcashSnapshot) {
    var discoveryDialog by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(walletText("Find transparent funds"), Modifier.weight(1f))
        Switch(checked = s.transparentEnabled, enabled = !c.busy, onCheckedChange = { enable ->
            if (enable) discoveryDialog = true else c.setTransparentDiscovery(false)
        })
    }
    if (discoveryDialog) AlertDialog(onDismissRequest = { discoveryDialog = false },
        title = { Text(walletText("Find transparent funds")) },
        text = { Text(walletText("Enabling this shares your public Zcash address with your lightwallet server so it can find incoming payments.")) },
        confirmButton = { TextButton(onClick = { discoveryDialog = false; c.setTransparentDiscovery(true) }) { Text(walletText("Confirm")) } },
        dismissButton = { TextButton(onClick = { discoveryDialog = false }) { Text(walletText("Cancel")) } })
}

@Composable
private fun FundingSource(c: ZcashWalletController, openBonsai: () -> Unit) {
    val s = c.snapshot ?: return
    var choosing by remember { mutableStateOf(false) }
    val bonsai = c.recipient.trim().isBonsaiRecipient()
    val shieldedLabel = if (bonsai) "Shielded · Ironwood" else "Shielded balance"
    val shieldedAvailable = if (bonsai) s.ironwoodSpendable else s.available
    val label = if (c.fromTransparent) "Legacy transparent balance" else shieldedLabel
    val balance = if (c.fromTransparent) s.legacySpendable else shieldedAvailable
    Surface(onClick = { choosing = true }, enabled = !c.busy,
        color = MaterialTheme.colorScheme.surfaceContainer, shape = RoundedCornerShape(16.dp)) {
        Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(walletText("Spend source"), style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(walletText(label) + " · " + balance.zec(), style = MaterialTheme.typography.titleMedium)
            }
            Icon(painterResource(R.drawable.ph_next), null, Modifier.size(18.dp))
        }
    }
    if (c.fromTransparent && !s.transparentReady) Text(walletText("Enable and sync the public balance before using it."))
    if (!choosing) return
    AlertDialog(onDismissRequest = { choosing = false }, title = { Text(walletText("Spend source")) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()).selectableGroup(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf(false, true).forEach { legacy ->
                    val enabled = !c.busy && (!legacy || !bonsai && s.transparentReady)
                    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).selectable(selected = legacy == c.fromTransparent, enabled = enabled, role = Role.RadioButton) {
                        c.selectTransparentSource(legacy)
                        choosing = false
                    }, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        RadioButton(selected = legacy == c.fromTransparent, onClick = null, enabled = enabled)
                        Column(Modifier.weight(1f)) {
                            Text(walletText(if (legacy) "Legacy transparent balance" else shieldedLabel))
                            Text((if (legacy) s.legacySpendable else shieldedAvailable).zec(), style = MaterialTheme.typography.labelMedium)
                        }
                    }
                }
                if (!bonsai && !s.transparentEnabled) DiscoverySwitch(c, s)
                else if (!bonsai && (!s.transparentSynced || !s.synced)) {
                    Text(walletText("Sync your wallet to see the ZEC received."))
                    TextButton(enabled = !c.busy, onClick = c::resumeSync) { Text(walletText("Resume synchronization")) }
                }
                HorizontalDivider()
                TextButton(enabled = !c.busy, onClick = { choosing = false; openBonsai() }) {
                    Text(walletText("Bonsai · PQ") + " ›")
                }
            }
        },
        confirmButton = { TextButton(onClick = { choosing = false }) { Text(walletText("Close")) } })
}

@Composable
private fun SendForm(c: ZcashWalletController, openBonsai: () -> Unit, openAssets: () -> Unit, onReview: () -> Unit) {
    val keyboard = LocalFocusManager.current
    val canReview = !c.busy && c.snapshot?.synced == true && c.snapshot?.uncertainTx == null
    val invoice = c.invoice
    if (invoice != null) {
        ZcashFact("Merchant", invoice.name)
        ZcashFact("Website", invoice.origin)
        ZcashFact("Recipient", invoice.address)
        ZcashFact("Amount", invoice.zatoshis.zec())
        if (invoice.memo.isNotBlank()) ZcashFact("Memo", invoice.memo)
        Button(enabled = canReview, onClick = { c.prepareSend(false, onReview) }, modifier = Modifier.fillMaxWidth()) {
            Text(walletText("Review invoice"))
        }
        if (c.snapshot?.synced != true) Text(walletText("Syncing"))
        TextButton(enabled = !c.busy, onClick = c::clearDraft) { Text(walletText("Cancel invoice")) }
        return
    }
    if (!c.externalRequest) FundingSource(c, openBonsai)
    OutlinedTextField(value = c.recipient, onValueChange = c::changeRecipient,
        label = { Text(walletText("Recipient or payment request")) }, enabled = !c.busy,
        modifier = Modifier.fillMaxWidth(), maxLines = 4)
    ZcashQrAction(enabled = !c.busy, onScan = { c.prefillPayment(it, external = false) })
    if (c.recipient.length > 8192) {
        ErrorText("Payment request is too large.")
        return
    }
    if (c.recipient.startsWith("zcash:")) {
        Button(onClick = c::parseInput, enabled = !c.busy) { Text(walletText("Open payment request")) }
        return
    }
    if (c.externalRequest) ZcashFact("Shielded balance", c.snapshot?.available.zec())
    OutlinedTextField(value = c.amount, onValueChange = c::changeAmount, enabled = !c.busy,
        label = { Text(walletText("Amount") + " (ZEC)") }, singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal), modifier = Modifier.fillMaxWidth())
    val tex = c.recipient.trimStart().isTexRecipient()
    val publicRecipient = c.recipient.trimStart().startsWith("t", ignoreCase = true)
    val publicTransfer = publicRecipient || c.fromTransparent
    val bonsai = c.recipient.trim().isBonsaiRecipient()
    if ((tex || bonsai) && c.externalRequest) {
        ErrorText("Choose the funding source in Send.")
        TextButton(enabled = !c.busy, onClick = c::clearDraft) { Text(walletText("Cancel")) }
        return
    }
    if (bonsai && c.fromTransparent) {
        Text(walletText("Choose shielded funds and remove the memo to pay a Bonsai address."))
        OutlinedButton(enabled = !c.busy, onClick = { c.selectTransparentSource(false) }) {
            Text(walletText("Shielded · Ironwood"))
        }
        return
    }
    if (bonsai && c.snapshot?.synced == true) {
        val available = c.snapshot?.ironwoodSpendable ?: 0L
        val hasOlderFunds = listOf("orchard", "sapling").any { (c.snapshot?.pools?.get(it) ?: 0L) > 0 }
        if (hasOlderFunds && (available == 0L || (ZcashAmount.parse(c.amount) ?: 0L) >= available)) {
            Text(walletText("Check your spendable Ironwood balance. Move older shielded funds to Ironwood first."))
            TextButton(enabled = !c.busy, onClick = openAssets) { Text(walletText("Move to Ironwood…")) }
        } else if (available == 0L) Text(walletText("No spendable Ironwood funds yet."))
    }
    if (tex && c.snapshot?.expiredTexTx != null) {
        Text(walletText("The TEX payment window ended. Check with the exchange and look for refunds before sending again."))
    }
    if (publicTransfer) {
        Text(walletText(when {
            bonsai -> "The Bonsai address and amount will be public. Change stays shielded."
            tex && !c.fromTransparent -> "TEX needs two transactions. A temporary public address forwards the amount to the exchange. You pay both fees."
            c.fromTransparent -> "The source and amount are public. A transparent recipient is also public."
            else -> "Recipient and amount are public. No private memo."
        }))
        if (c.fromTransparent) Text(walletText("Any change automatically returns to your shielded balance."))
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(c.allowTransparent, c::allowPublicRecipient, enabled = !c.busy)
            Text(walletText("Allow public transfer"))
        }
    }
    if (!publicRecipient) {
        OutlinedTextField(value = c.memo, onValueChange = c::changeMemo, enabled = !c.busy,
            label = { Text(walletText("Memo · optional")) }, modifier = Modifier.fillMaxWidth())
    }
    val ready = canReview && c.recipient.isNotBlank() && (!publicTransfer || c.allowTransparent) &&
        (!c.fromTransparent || c.snapshot?.transparentReady == true) &&
        (!bonsai || (c.snapshot?.ironwoodSpendable ?: 0L) > 0L)
    Button(onClick = { keyboard.clearFocus(); c.prepareSend(false, onReview) },
        enabled = ready && ZcashAmount.parse(c.amount) != null, modifier = Modifier.fillMaxWidth()) {
        Text(walletText("Review payment"))
    }
    if (!tex) TextButton(onClick = { keyboard.clearFocus(); c.prepareSend(true, onReview) }, enabled = ready) {
        Text(walletText("Maximum spendable"))
    }
    if (c.snapshot?.uncertainNearFunding == true) NearFundingRecoveryNotice()
    else if (c.snapshot?.uncertainTx != null) Text(walletText("Open Activity to check or retry the original transaction. This request cannot create a second payment."))
    else if (c.snapshot?.synced != true) {
        Text(walletText("Synchronization progress"))
        OutlinedButton(onClick = c::resumeSync) { Text(walletText("Resume synchronization")) }
    }
}

@Composable
private fun PublicFunds(c: ZcashWalletController, s: ZcashSnapshot, open: (ZcashSection) -> Unit, onReview: () -> Unit) {
    ZcashFact("Legacy transparent balance", c.balances.legacy.zec())
    if (c.balances.legacy != null) ZcashFact("Spendable now", s.legacySpendable.zec())
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Button(enabled = !c.busy && s.transparentReady && s.uncertainTx == null && c.balances.legacy != null,
            onClick = { c.clearDraft(); c.selectTransparentSource(true); open(ZcashSection.Send) },
            modifier = Modifier.weight(1f)) { Text(walletText("Send")) }
        OutlinedButton(enabled = !c.busy && !s.receivers["transparent"].isNullOrBlank(),
            onClick = { open(ZcashSection.Receive) }, modifier = Modifier.weight(1f)) { Text(walletText("Receive")) }
    }
    DiscoverySwitch(c, s)
    if (s.transparentEnabled && (!s.synced || !s.transparentSynced)) Text(
        walletText("Sync your wallet to see the ZEC received."), style = MaterialTheme.typography.bodyMedium)
    if (s.transparentEnabled && (s.legacySpendable ?: 0) > 0) Button(
        onClick = { c.prepareShield(onReview) }, enabled = !c.busy && s.synced && s.transparentSynced && s.uncertainTx == null,
    ) { Text(walletText("Review shielding")) }
    var confirmScan by remember { mutableStateOf(false) }
    TextButton(enabled = !c.busy && s.synced, onClick = { confirmScan = true }) {
        Text(walletText("Check for exchange refunds"))
    }
    if (confirmScan) AlertDialog(onDismissRequest = { confirmScan = false },
        title = { Text(walletText("Check for exchange refunds")) },
        text = { Text(walletText("This shares your temporary TEX addresses, including unused recovery addresses, with your wallet server for one scan.")) },
        confirmButton = { TextButton(onClick = { confirmScan = false; c.scanTexRefunds() }) { Text(walletText("Confirm")) } },
        dismissButton = { TextButton(onClick = { confirmScan = false }) { Text(walletText("Cancel")) } })
    if (s.refundScanCurrent && s.texRefunds.isEmpty()) Text(walletText("No exchange refunds found."))
    s.texRefunds.forEach { refund ->
        ZcashFact("Legacy transparent address", refund.address)
        ZcashFact("Amount", refund.balance.zec())
        if (!s.refundScanCurrent) Text(walletText("Check for exchange refunds again before shielding."))
        else OutlinedButton(enabled = !c.busy && s.uncertainTx == null, onClick = { c.prepareTexRefund(refund, onReview) }) {
            Text(walletText("Review shielding"))
        }
    }
}

@Composable
private fun PaymentReview(c: ZcashWalletController, authorize: ((() -> Unit) -> Unit), onBack: () -> Unit, success: () -> Unit) {
    ZcashHeading("Review transaction")
    val p = c.review
    if (p == null) {
        if (!c.busy) TextButton(onClick = onBack) { Text(walletText("Edit transaction")) }
        return
    }
    c.invoice?.let { ZcashFact("Merchant", it.name); ZcashFact("Website", it.origin) }
    if (p.kind == "transfer") ZcashFact("Spend source",
        walletText(when {
            p.bonsaiDestination -> "Shielded · Ironwood"
            p.sourceAddress != null -> "Legacy transparent balance"
            else -> "Shielded balance"
        }))
    p.sourceAddress?.let {
        ZcashFact("Legacy transparent address", it)
        if (p.kind == "transfer") {
            Text(walletText("The source and amount are public. A transparent recipient is also public."))
            Text(walletText("Any change automatically returns to your shielded balance."))
        }
    }
    if (p.bonsaiDestination && c.ownBonsaiDraft) {
        Text(walletText("Ironwood → Bonsai"), style = MaterialTheme.typography.titleMedium)
        Text(walletText("Only the network fee reduces your total ZEC."))
    }
    ZcashFact(if (p.bonsaiDestination) "Bonsai · PQ" else "Recipient", p.recipient)
    ZcashFact("Amount", p.amount.zec())
    if (p.firstFee != null) {
        Text(walletText("TEX needs two transactions. A temporary public address forwards the amount to the exchange. You pay both fees."))
        ZcashFact("1 · Funding fee", p.firstFee.zec())
        ZcashFact("2 · Delivery fee", p.secondFee.zec())
    }
    ZcashFact(if (p.firstFee != null) "Total network fees" else "Network fee", p.fee.zec())
    ZcashFact(if (p.bonsaiDestination) "You pay" else "Total", (p.amount + p.fee).zec())
    if (p.memo.isNotEmpty()) ZcashFact("Memo", p.memo)
    if (p.bonsaiDestination) {
        if ((p.shieldedChange ?: 0) > 0) ZcashFact("Shielded change", p.shieldedChange.zec())
        Text(walletText("The Bonsai address and amount will be public. Change stays shielded."))
    } else if (p.destinationPool == "transparent") Text(walletText("Public recipient and amount"))
    if (p.kind == "shielding") Text(walletText("Shielding improves privacy for future use, but this transaction publicly links the source address and its spent outputs. The recipient is your own wallet."))
    if (p.kind == "migration") {
        ZcashFact("Spend source", p.sourcePools.joinToString())
        ZcashFact("Destination", p.destinationPool)
    }
    var expired by remember(p.id) { mutableStateOf(p.expiresAt <= System.currentTimeMillis() / 1000) }
    LaunchedEffect(p.id) {
        delay((p.expiresAt * 1000 - System.currentTimeMillis()).coerceAtLeast(0))
        expired = true
    }
    if (expired) Text(walletText("Review expired. Edit to refresh."))
    Button(onClick = { authorize { c.submit(p.id, success) } }, enabled = !c.busy && !expired, modifier = Modifier.fillMaxWidth()) {
        Text(walletText(if (p.kind == "shielding") "Approve shielding" else "Approve and send"))
    }
    TextButton(onClick = onBack, enabled = !c.busy) { Text(walletText("Cancel")) }
}

@Composable
private fun NearFundingRecoveryNotice() {
    Text(walletText("NEAR wallet") + " → " + walletText("History"), style = MaterialTheme.typography.titleMedium,
        color = MaterialTheme.colorScheme.primary)
    Text(walletText("A payment needs recovery. Open its history entry to continue safely."))
    Text(walletText("Do not pay again."), style = MaterialTheme.typography.labelLarge)
}

@Composable
private fun RecoveryRow(
    c: ZcashWalletController, authorize: ((() -> Unit) -> Unit), onCopy: (String) -> Unit,
    openAssets: () -> Unit, onSubmitted: () -> Unit,
) {
    val s = c.snapshot ?: return
    if (s.expiredTexTx != null) {
        Text(walletText("The TEX payment window ended. Check with the exchange and look for refunds before sending again."))
        CopyValue("2 · Delivery transaction", s.expiredTexTx, onCopy, shorten = true)
        TextButton(enabled = !c.busy, onClick = openAssets) { Text(walletText("Check for exchange refunds")) }
        return
    }
    val txid = s.uncertainTx ?: return
    if (s.uncertainNearFunding) {
        NearFundingRecoveryNotice()
        CopyValue("Deposit transaction ID", txid, onCopy, shorten = true)
        return
    }
    val funding = s.texFundingTx
    var confirm by remember(txid, funding) { mutableStateOf(false) }
    Text(walletText(when (s.texStage) {
        "funding" -> "1 · Exchange funding pending"
        "delivery" -> "2 · Exchange delivery pending"
        else -> "Pending confirmation"
    }))
    if (funding != null) {
        Text(walletText("Resume the saved payment. No new transaction will be signed."))
        CopyValue("1 · Funding transaction", funding, onCopy, shorten = true)
        CopyValue("2 · Delivery transaction", txid, onCopy, shorten = true)
    }
    OutlinedButton(onClick = { confirm = true }, enabled = !c.busy) { Text(walletText("Retry saved transaction")) }
    if (confirm) AlertDialog(onDismissRequest = { confirm = false },
        title = { Text(walletText("Retry saved transaction")) },
        text = { Column(Modifier.verticalScroll(rememberScrollState())) {
            if (funding != null) {
                Text(walletText("1 · Funding transaction"))
                Text(funding, fontFamily = FontFamily.Monospace)
                Text(walletText("2 · Delivery transaction"))
            }
            Text(txid, fontFamily = FontFamily.Monospace)
        } },
        confirmButton = { TextButton(onClick = { confirm = false; authorize { c.retrySaved(txid, funding, onSubmitted) } }) { Text(walletText("Retry")) } },
        dismissButton = { TextButton(onClick = { confirm = false }) { Text(walletText("Cancel")) } })
}

@Composable
private fun BonsaiActivity(c: ZcashWalletController, includeConfirmed: Boolean, open: () -> Unit) {
    val status = c.bonsai.status ?: return
    val pending = status.pending
    val id = pending?.txid ?: status.confirmedTxid?.takeIf { includeConfirmed } ?: return
    // The private scan may find the receipt before the user refreshes the public account.
    // Don't duplicate that receipt or show an obsolete pending state in Activity.
    if (c.snapshot?.transactions?.any { it.id == id } == true) return
    val state = when {
        pending == null -> "Confirmed"
        pending.unknown -> "Submission not confirmed"
        else -> "Pending confirmation"
    }
    WalletRow(if (c.bonsai.isShield(id)) "Shielding" else "Bonsai · PQ", walletText(state)) {
        if (!c.busy) open()
    }
}

@Composable
private fun Transactions(c: ZcashWalletController, rows: List<ZcashTransaction>, hide: Boolean = false, onReady: () -> Unit) {
    if (rows.isEmpty() && c.bonsai.status?.pending == null && c.bonsai.status?.confirmedTxid == null &&
        c.submitted == null && c.snapshot?.uncertainTx == null) Row(Modifier.padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Icon(painterResource(R.drawable.ph_clock), null, Modifier.size(19.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(walletText("No activity yet"), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    rows.forEach { row ->
        val move = c.moveAmount(row.id)
        val shield = c.bonsai.isShield(row.id)
        val title = when {
            shield || row.shielding -> "Shielding"
            move != null -> "Ironwood → Bonsai"
            row.amount == null || row.amount == 0L -> "Transaction"
            row.amount < 0 -> "Sent Zcash"
            else -> "Received Zcash"
        }
        Row(Modifier.fillMaxWidth().clickable(enabled = !c.busy) { c.showTransaction(row.id, onReady) }.padding(vertical = 10.dp),
            horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            Icon(painterResource(when {
                shield || row.shielding -> R.drawable.ph_shield
                move != null -> R.drawable.ph_swap
                row.amount != null && row.amount > 0 -> R.drawable.ph_receive
                else -> R.drawable.ph_send
            }),
                null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(20.dp))
            Column(Modifier.weight(1f).padding(horizontal = 10.dp)) {
                Text(walletText(title), fontWeight = FontWeight.SemiBold)
                val status = transactionStatus(row.status)
                Text(if (shield) walletText("Bonsai → Ironwood") + " · " + status else status,
                    color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
            }
            val amount = move ?: row.amount?.takeIf { !shield || it > 0 }
            val spoken = if (hide) walletText("Balances hidden") else amount.zec()
            Text(if (hide) "••••" else if (amount == null) "—" else compactZec(amount) + " ZEC",
                style = MaterialTheme.typography.labelLarge,
                modifier = Modifier.clearAndSetSemantics { contentDescription = spoken })
        }
        HorizontalDivider()
    }
}

@Composable
private fun transactionStatus(status: String) = walletText(when (status) {
    "confirmed" -> "Confirmed"
    "pending" -> "Pending confirmation"
    "expired" -> "Expired"
    else -> status
})

@Composable
internal fun ZcashHeading(label: String) = Text(walletText(label), style = MaterialTheme.typography.headlineMedium,
    fontWeight = FontWeight.Bold, modifier = Modifier.semantics { heading() })

@Composable
private fun WalletRow(label: String, value: String, click: () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button, onClick = click).padding(vertical = 8.dp),
        horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
        Text(walletText(label), modifier = Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        Text(value, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
    }
}

@Composable
internal fun CopyValue(label: String, value: String, copy: (String) -> Unit, shorten: Boolean = false) {
    var copied by remember(value) { mutableStateOf(false) }
    var expanded by remember(value) { mutableStateOf(false) }
    LaunchedEffect(copied) { if (copied) { delay(1800); copied = false } }
    Column(Modifier.fillMaxWidth()) {
        Text(walletText(label), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Row(verticalAlignment = Alignment.CenterVertically) {
            val toggles = shorten && value.length > 26
            Box(Modifier.weight(1f).then(if (toggles) Modifier.heightIn(min = 48.dp)
                .clickable(role = Role.Button, onClickLabel = walletText(if (expanded) "Hide details" else "View details")) {
                    expanded = !expanded
                } else Modifier), contentAlignment = Alignment.CenterStart) {
                Text(if (toggles && !expanded) value.take(12) + "…" + value.takeLast(10) else value,
                    fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
            }
            TextButton(onClick = { copy(value); copied = true }) {
                Text(walletText(if (copied) "Copied" else "Copy"))
            }
        }
    }
}

@Composable
internal fun ZcashFact(label: String, value: String) {
    Column {
        Text(walletText(label), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, style = MaterialTheme.typography.bodyLarge)
    }
}

@Composable
internal fun ErrorText(message: String) = Text(walletText(message), color = MaterialTheme.colorScheme.error,
    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })

internal fun Long?.zec() = if (this == null) "—" else "${ZcashAmount.format(this)} ZEC"
