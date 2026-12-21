package xyz.zucchinifi.wallet

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog

@Composable
internal fun SwapComposer(
    catalog: NearCatalog, external: List<GatewayAsset>, source: GatewayAsset, destination: GatewayAsset,
    enabled: Boolean, amount: String, address: String, changeAmount: (String) -> Unit, changeAddress: (String) -> Unit,
    reverse: () -> Unit, select: (GatewayAsset) -> Unit,
) {
    var picking by remember { mutableStateOf(false) }
    val sendZec = source.id == GatewayOperations.ZEC
    val asset = if (sendZec) destination else source
    val amountLabel = walletText("Amount in {{asset}}").replace("{{asset}}", source.symbol)
    SwapPanel {
        SwapLabel("You pay")
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            val typography = MaterialTheme.typography
            val style = when {
                amount.length > 12 -> typography.titleMedium
                amount.length > 6 -> typography.headlineSmall
                else -> typography.displaySmall
            }
            BasicTextField(
                value = amount, onValueChange = changeAmount, enabled = enabled, singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal, imeAction = ImeAction.Next),
                textStyle = style.copy(fontWeight = FontWeight.SemiBold, textDirection = TextDirection.Ltr,
                    color = MaterialTheme.colorScheme.onSurface),
                cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                modifier = Modifier.weight(1f).heightIn(min = 56.dp).semantics { contentDescription = amountLabel },
                decorationBox = { input ->
                    Box(contentAlignment = Alignment.CenterStart) {
                        if (amount.isEmpty()) Text("0", style = style, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        input()
                    }
                },
            )
            SwapAsset(catalog, source, enabled) { picking = true }
        }
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            HorizontalDivider(Modifier.weight(1f))
            FilledIconButton(onClick = reverse, enabled = enabled, modifier = Modifier.size(48.dp),
                shape = RoundedCornerShape(16.dp), colors = IconButtonDefaults.filledIconButtonColors(
                    containerColor = MaterialTheme.colorScheme.primaryContainer, contentColor = MaterialTheme.colorScheme.primary)) {
                Icon(painterResource(R.drawable.ph_swap), walletText("Reverse swap direction"), Modifier.size(24.dp).rotate(90f))
            }
            HorizontalDivider(Modifier.weight(1f))
        }
        SwapLabel("You receive")
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(walletText("Quote shown next"), modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant)
            SwapAsset(catalog, destination, enabled) { picking = true }
        }
    }
    OutlinedTextField(
        value = address, onValueChange = changeAddress, enabled = enabled,
        label = { Text(walletText(if (sendZec) "Recipient address" else "Refund address")) },
        supportingText = {
            Text(walletText("Use a {{network}} address you control.")
                .replace("{{network}}", asset.label.substringAfter(" · ")))
        },
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Ascii, imeAction = ImeAction.Done),
        textStyle = MaterialTheme.typography.bodyMedium.copy(textDirection = TextDirection.Ltr),
        maxLines = 4, shape = RoundedCornerShape(16.dp), modifier = Modifier.fillMaxWidth(),
    )
    if (picking) GatewayAssetPicker(catalog, external, asset, { picking = false }) {
        picking = false
        select(it)
    }
}

@Composable
private fun SwapAsset(catalog: NearCatalog, asset: GatewayAsset, enabled: Boolean, pick: () -> Unit) {
    val external = asset.id != GatewayOperations.ZEC
    val shape = RoundedCornerShape(16.dp)
    val control = if (external) Modifier.background(MaterialTheme.colorScheme.surfaceContainerHighest)
        .clickable(enabled = enabled, role = Role.Button, onClickLabel = walletText("Choose asset"), onClick = pick)
        else Modifier
    Row(Modifier.widthIn(max = 156.dp).clip(shape).then(control).heightIn(min = 56.dp)
        .padding(horizontal = 10.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        SwapAssetLabel(catalog, asset)
        if (external) Icon(painterResource(R.drawable.ph_expand), null, Modifier.size(15.dp))
    }
}

@Composable
private fun RowScope.SwapAssetLabel(catalog: NearCatalog, asset: GatewayAsset) {
    if (catalog.matches(asset)) NearHoldingIcon(asset.symbol)
    else Icon(painterResource(R.drawable.ph_public), null, Modifier.size(28.dp))
    Column(Modifier.weight(1f, fill = false)) {
        Text(asset.symbol, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Bold)
        Text(asset.label.substringAfter(" · "), style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
internal fun GatewayAssetPicker(
    catalog: NearCatalog, assets: List<GatewayAsset>, selected: GatewayAsset,
    close: () -> Unit, choose: (GatewayAsset) -> Unit,
) {
    var search by remember { mutableStateOf("") }
    val query = search.trim()
    val matches = assets.filter { it.label.contains(query, ignoreCase = true) || it.chain.contains(query, ignoreCase = true) }
    Dialog(onDismissRequest = close) {
        Surface(shape = RoundedCornerShape(24.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
            Column(Modifier.fillMaxWidth().heightIn(max = 520.dp).padding(18.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(walletText("Choose asset"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                OutlinedTextField(search, { search = it }, singleLine = true,
                    label = { Text(walletText("Search assets")) }, modifier = Modifier.fillMaxWidth(),
                    keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Done))
                if (matches.isEmpty()) Text(walletText("Assets") + " · 0", color = MaterialTheme.colorScheme.onSurfaceVariant)
                else LazyColumn(Modifier.weight(1f, fill = false).selectableGroup()) {
                    items(matches, key = { it.id }) { asset ->
                        val active = asset.id == selected.id
                        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp))
                            .selectable(active, role = Role.RadioButton) { choose(asset) }.heightIn(min = 60.dp)
                            .padding(horizontal = 8.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            SwapAssetLabel(catalog, asset)
                            if (active) Icon(painterResource(R.drawable.ph_check), null, tint = MaterialTheme.colorScheme.primary)
                        }
                    }
                }
                TextButton(onClick = close, modifier = Modifier.align(Alignment.End)) { Text(walletText("Cancel")) }
            }
        }
    }
}

@Composable
internal fun SwapHeader(title: String, action: String, enabled: Boolean, click: () -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(walletText(title), Modifier.weight(1f).semantics { heading() },
            style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold)
        if (action == "History") IconButton(onClick = click, enabled = enabled) {
            Icon(painterResource(R.drawable.ph_history), walletText("Swap history"), Modifier.size(24.dp))
        } else TextButton(onClick = click, enabled = enabled) { Text(walletText(action)) }
    }
}

@Composable
internal fun SwapPanel(content: @Composable ColumnScope.() -> Unit) {
    Surface(shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp), content = content)
    }
}

@Composable
private fun SwapLabel(label: String, modifier: Modifier = Modifier) {
    Text(walletText(label), modifier, style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
internal fun SwapLine(label: String, value: String, highlight: Boolean = false) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        SwapLabel(label, Modifier.weight(0.45f))
        Text(value, Modifier.weight(0.55f), style = MaterialTheme.typography.titleSmall, textAlign = TextAlign.End,
            fontWeight = if (highlight) FontWeight.Bold else FontWeight.Medium,
            color = if (highlight) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface)
    }
}

@Composable
internal fun SwapAddresses(recipient: String, refund: String) {
    SwapPanel {
        SwapLabel("Recipient address")
        Text(recipient, style = MaterialTheme.typography.bodySmall.copy(textDirection = TextDirection.Ltr),
            fontFamily = FontFamily.Monospace)
        HorizontalDivider()
        SwapLabel("Refund address")
        Text(refund, style = MaterialTheme.typography.bodySmall.copy(textDirection = TextDirection.Ltr),
            fontFamily = FontFamily.Monospace)
    }
}

@Composable
internal fun SwapDisclosure(message: String) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Icon(painterResource(R.drawable.ph_public), null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
        Text(walletText(message), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
internal fun SwapButton(label: String, enabled: Boolean, click: () -> Unit) {
    Button(onClick = click, enabled = enabled, modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp)) {
        Text(walletText(label), textAlign = TextAlign.Center)
    }
}
