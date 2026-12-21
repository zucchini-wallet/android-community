package xyz.zucchinifi.wallet

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import java.text.DecimalFormatSymbols
import java.util.Locale

internal enum class NearRoute(val title: String) {
    FUND("Add funds"), CONVERT("Convert to ZEC"), SEND("Send")
}

internal data class NearDraft(
    val route: NearRoute,
    val source: String? = null,
    val destination: String? = null,
    val amount: String = "",
    val recipient: String = "",
)

// Accept the active keyboard's decimal mark. Never remove grouping, round, or truncate input.
internal fun nearAmount(text: String, locale: Locale): String {
    val decimal = DecimalFormatSymbols.getInstance(locale).decimalSeparator
    val plain = text.trim().map { c ->
        when {
            c == decimal -> '.'
            c.isDigit() -> c.digitToInt().digitToChar()
            else -> c
        }
    }.joinToString("")
    return if (plain.startsWith('.')) "0$plain" else plain
}

internal fun nearAmountError(amount: String, decimals: Int, available: String?, funding: Boolean): String? {
    if (amount.isEmpty()) return null
    if (amount.length > 160) return "Check the amounts before continuing."
    val atomic = try { GatewayOperations.toAtomic(amount, decimals) } catch (_: IllegalArgumentException) {
        return if (amount.toBigDecimalOrNull()?.signum() == 0) "The amount must be greater than zero."
        else if (funding) "Enter a ZEC amount with no more than 8 decimal places." else "Check the amounts before continuing."
    }
    if (!NearChecks.amount(atomic, true)) return "Check the amounts before continuing."
    if (available == null) return "Balance unavailable"
    val difference = atomic.toBigInteger().compareTo(available.toBigInteger())
    return when {
        difference > 0 || funding && difference == 0 -> "There is not enough available balance, or this account needs recovery."
        else -> null
    }
}

internal fun nearRecipientValid(text: String): Boolean =
    text.trim().let { it.length in 1..512 && it.all { c -> c.code in 33..126 } }

@Composable
internal fun NearForm(
    catalog: NearCatalog, holdings: PrivateHoldings, draft: NearDraft, busy: Boolean, change: (NearDraft) -> Unit,
    preview: (GatewayAsset, GatewayAsset, String) -> Unit,
) {
    val funding = draft.route == NearRoute.FUND
    val conversion = draft.route == NearRoute.CONVERT
    val assets = remember(holdings) { holdings.assets.sortedBy { it.label } }
    val sources = remember(assets, draft.route, holdings) {
        assets.filter { if (funding) it.id == GatewayOperations.ZEC else it.id in holdings.balances }
    }
    val targets = remember(assets, draft.route) {
        assets.filter { if (conversion) it.id == GatewayOperations.ZEC else funding || NearChecks.externalDestination(it.id) }
    }
    val source = sources.firstOrNull { it.id == draft.source } ?: sources.firstOrNull()
    val target = targets.firstOrNull { it.id == draft.destination } ?: targets.firstOrNull { it.id == GatewayOperations.ZEC }
        ?: targets.firstOrNull()
    if (source == null || target == null || (conversion && source.id != draft.source)) {
        ErrorText("No supported holding is available to convert.")
        return
    }

    val available = if (funding) holdings.availableZec?.toString() else holdings.balances[source.id]
    val amount = nearAmount(draft.amount, LocalConfiguration.current.locales[0])
    val error = nearAmountError(amount, source.decimals, available, funding)
    val external = draft.route == NearRoute.SEND
    val addressOK = !external || nearRecipientValid(draft.recipient)
    val focus = LocalFocusManager.current
    NearPanel {
        NearAssetChoice(catalog, if (funding) "Shielded balance" else "Pay with", source, sources,
            enabled = !busy && !conversion) {
            if (it.id != source.id) change(draft.copy(source = it.id, amount = ""))
        }
        OutlinedTextField(
            value = draft.amount, onValueChange = { change(draft.copy(amount = it)) },
            singleLine = true, isError = error != null, enabled = !busy, shape = RoundedCornerShape(16.dp),
            label = { Text(walletText("Amount in {{asset}}").replace("{{asset}}", source.symbol)) },
            textStyle = MaterialTheme.typography.titleLarge.copy(textDirection = TextDirection.Ltr),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal), modifier = Modifier.fillMaxWidth(),
        )
        Text(available?.let { "${walletText("Available balance")} · ${source.format(it)} ${source.symbol}" }
            ?: walletText("Balance unavailable"), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (error != null) ErrorText(error)
    }
    NearPanel {
        NearAssetChoice(catalog, if (external) "Recipient receives" else "Your NEAR wallet receives", target, targets, !busy) {
            if (it.id != target.id) change(draft.copy(destination = it.id, recipient = ""))
        }
        if (external) {
            val invalid = draft.recipient.isNotEmpty() && !addressOK
            OutlinedTextField(draft.recipient, { change(draft.copy(recipient = it)) }, enabled = !busy,
                label = { Text(walletText("Recipient address")) }, isError = invalid,
                keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Ascii),
                textStyle = MaterialTheme.typography.bodyMedium.copy(textDirection = TextDirection.Ltr),
                maxLines = 5, shape = RoundedCornerShape(16.dp), modifier = Modifier.fillMaxWidth())
            if (invalid) ErrorText("Enter a recipient address.")
            Text(walletText("Use the {{network}} network only").replace("{{network}}", target.label.substringAfter(" · ")),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary)
        }
    }
    Text(walletText(when (draft.route) {
        NearRoute.FUND -> "The deposit amount is public. Your shielded source address is not included in the payment request."
        NearRoute.CONVERT -> "This converts a holding inside your NEAR wallet. No funds are sent to another address."
        NearRoute.SEND -> "Your Intents balance is private. Zcash deposits and destination-chain payments remain visible on their networks."
    }), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    GatewayAction("Preview quote", !busy && amount.isNotEmpty() && error == null && addressOK) {
        focus.clearFocus()
        preview(source, target, amount)
    }
}

@Composable
internal fun NearPanel(content: @Composable ColumnScope.() -> Unit) {
    Surface(shape = RoundedCornerShape(18.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp), content = content)
    }
}

@Composable
private fun NearAssetChoice(catalog: NearCatalog, label: String, asset: GatewayAsset, choices: List<GatewayAsset>, enabled: Boolean,
                            choose: (GatewayAsset) -> Unit) {
    var picking by remember { mutableStateOf(false) }
    val selectable = choices.size > 1 && enabled
    Row(Modifier.fillMaxWidth().then(if (selectable) Modifier.clickable(role = Role.Button) { picking = true } else Modifier)
        .heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        NearHoldingIcon(asset.symbol)
        Column(Modifier.weight(1f)) {
            Text(walletText(label), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(asset.label, style = MaterialTheme.typography.titleMedium)
        }
        if (selectable) Icon(painterResource(R.drawable.ph_expand), null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
    }
    if (picking && selectable) GatewayAssetPicker(catalog, choices, asset, { picking = false }) {
        picking = false
        choose(it)
    }
}
