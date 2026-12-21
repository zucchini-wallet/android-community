package xyz.zucchinifi.wallet

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

private enum class Receiver { Unified, Legacy }

/** QR, visible address, and copy always refer to the exact same value. */
@Composable
internal fun ReceivingCode(content: String, request: Boolean, copy: (String) -> Unit) {
    val qr = remember(content) { runCatching { addressQr(content).asImageBitmap() }.getOrNull() }
    var full by remember(content) { mutableStateOf(false) }
    var copied by remember(content) { mutableStateOf(false) }
    LaunchedEffect(copied, content) { if (copied) { delay(1800); copied = false } }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        if (qr != null) Image(qr, walletText("QR code for your receiving address or payment request"),
            Modifier.size(214.dp).clip(RoundedCornerShape(14.dp)))
        else ErrorText("The receive QR code could not be rendered.")
        TextButton(onClick = { full = !full }) {
            Text(if (full || content.length <= 28) content else content.take(12) + "…" + content.takeLast(10),
                fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center,
                modifier = Modifier.weight(1f, fill = false))
            Icon(painterResource(if (full) R.drawable.ph_expand else R.drawable.ph_next),
                walletText(if (full) "Hide details" else "View details"), Modifier.size(14.dp))
        }
        Button(onClick = { copy(content); copied = true }, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
            Icon(painterResource(if (copied) R.drawable.ph_check else R.drawable.ph_copy), null, Modifier.size(19.dp))
            Spacer(Modifier.width(8.dp))
            Text(walletText(if (copied) "Copied" else if (request) "Copy payment request" else "Copy address"))
        }
    }
}

@Composable
internal fun ReceiveFunds(c: ZcashWalletController, copy: (String) -> Unit, legacy: Boolean, openBonsai: () -> Unit) {
    val s = c.snapshot ?: return
    val transparent = s.receivers["transparent"]?.takeIf { it.isNotBlank() }
    var choice by remember(c, s.address) { mutableStateOf(if (legacy) Receiver.Legacy else Receiver.Unified) }
    val unified = choice == Receiver.Unified
    val address = if (unified) s.address else transparent
    if (address.isNullOrBlank()) {
        ErrorText("Address unavailable")
        return
    }
    var editRequest by remember(address) { mutableStateOf(false) }
    var amount by remember(address) { mutableStateOf("") }
    var memo by remember(address) { mutableStateOf("") }
    var uri by remember(address) { mutableStateOf<String?>(null) }
    val request = uri
    ZcashHeading(if (request != null || editRequest) "ZIP-321 payment request" else "Receive ZEC")
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(walletText(if (unified) "Unified Address" else "Legacy transparent address"),
            fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.titleMedium)
        Text(walletText(if (unified) "Shielded address" else "Transparent · public"),
            style = MaterialTheme.typography.bodyMedium,
            color = if (unified) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.primary)
    }
    if (editRequest) {
        OutlinedTextField(value = amount, onValueChange = { amount = it.take(32) },
            singleLine = true, label = { Text(walletText("Amount") + " (ZEC)") },
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal), modifier = Modifier.fillMaxWidth())
        OutlinedTextField(value = memo, onValueChange = { memo = it.take(512) },
            label = { Text(walletText("Memo · optional")) }, modifier = Modifier.fillMaxWidth())
        Text(walletText("The amount and memo are visible to anyone with this request."))
        Button(onClick = { c.buildRequest(address, amount, memo) { uri = it; editRequest = false } },
            enabled = !c.busy && unified && (amount.isBlank() || ZcashAmount.parse(amount) != null) && memo.toByteArray().size <= 512) {
            Text(walletText("Create payment request"))
        }
        TextButton(onClick = { editRequest = false }, enabled = !c.busy) { Text(walletText("Cancel")) }
        return
    }
    ReceivingCode(request ?: address, request != null, copy)
    if (request != null) {
        if (amount.isNotBlank()) ZcashFact("Amount", "$amount ZEC")
        if (memo.isNotBlank()) ZcashFact("Memo", memo)
        TextButton(onClick = { uri = null }) { Text(walletText("Back")) }
        return
    }
    Column {
        Text(walletText("Other addresses"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        if (!unified) BalanceRow(R.drawable.ph_shield, "Unified Address", "Shielded address", "",
            MaterialTheme.colorScheme.tertiary) { choice = Receiver.Unified }
        val ready = c.balances.bonsai != null
        val last = c.bonsai.checked?.address?.takeIf { ready }
        val subtitle = if (c.balances.awaitingActivation) "After NU8" else "Public · Post-quantum"
        BalanceRow(R.drawable.ph_bonsai, "Bonsai", subtitle, last?.let { it.take(6) + "…" + it.takeLast(5) }.orEmpty(),
            MaterialTheme.colorScheme.primary, enabled = !c.busy, open = openBonsai)
        if (unified && transparent != null) BalanceRow(R.drawable.ph_public, "Legacy", "Transparent · public", "",
            MaterialTheme.colorScheme.onSurfaceVariant) { choice = Receiver.Legacy }
        if (unified) {
            HorizontalDivider()
            BalanceRow(R.drawable.ph_qr, "Payment request", "Amount and memo", "",
                MaterialTheme.colorScheme.onSurfaceVariant, enabled = !c.busy) { editRequest = true }
        }
    }
}

