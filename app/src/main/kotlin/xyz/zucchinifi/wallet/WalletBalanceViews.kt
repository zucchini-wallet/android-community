package xyz.zucchinifi.wallet

import androidx.annotation.DrawableRes
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private const val MASK = "••••"

@Composable
internal fun compactZec(value: Long?): String {
    val locale = LocalResources.current.configuration.locales[0]
    val format = remember(locale) {
        java.text.NumberFormat.getNumberInstance(locale).apply {
            maximumFractionDigits = 4
            roundingMode = java.math.RoundingMode.DOWN
        }
    }
    return when {
        value == null -> "—"
        value in 1..9_999 -> "<" + format.format(java.math.BigDecimal("0.0001"))
        value in -9_999..-1 -> "−<" + format.format(java.math.BigDecimal("0.0001"))
        else -> format.format(java.math.BigDecimal.valueOf(value, 8))
    }
}

@Composable
internal fun WalletHero(c: ZcashWalletController, showDetails: () -> Unit) {
    val amounts = c.balances
    val label = when {
        amounts.known == null -> "Zcash"
        !amounts.current -> "Last known shielded balance"
        amounts.complete -> "Total Zcash"
        else -> "Known balance"
    }
    val hidden = c.amountsHidden
    val caption = when {
        c.syncError != null -> walletText("Sync needs attention")
        c.paused -> walletText("Paused")
        c.snapshot?.uncertainTx != null -> walletText("Submission not confirmed")
        !amounts.current -> walletText("Syncing")
        hidden -> walletText("View details")
        amounts.spendable != null -> walletText("{{amount}} ZEC available privately")
            .replace("{{amount}}", compactZec(amounts.spendable))
        else -> walletText("Balance unavailable")
    }
    Box(Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp))
        .background(Brush.linearGradient(listOf(Color(0xFF223827), Color(0xFF2C3521))))
        .clickable(role = Role.Button, onClickLabel = walletText("View details"), onClick = showDetails)) {
        Canvas(Modifier.matchParentSize()) {
            val ribbon = Brush.horizontalGradient(listOf(Color.Transparent, Color(0x17C1E9A4), Color(0x87F6D35D)),
                startX = size.width * .46f, endX = size.width * .96f)
            val w = size.width
            val h = size.height
            repeat(38) { i ->
                val t = i / 37f
                val path = Path().apply {
                    moveTo(w * (.3f + .18f * t), h * 1.11f)
                    cubicTo(w * .73f, h * (.89f - .26f * t), w * (.64f + .23f * t),
                        h * (.95f - .35f * t), w * (.82f + .12f * t), h * (.32f + .16f * t))
                    cubicTo(w * .94f, h * (.02f + .22f * t), w * (.93f + .13f * t), h * -.04f,
                        w * (1.03f + .16f * t), h * -.22f)
                }
                drawPath(path, ribbon, style = Stroke(.68.dp.toPx()))
            }
        }
        Column(Modifier.padding(start = 18.dp, end = 18.dp, top = 5.dp, bottom = 16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(walletText(label), style = MaterialTheme.typography.labelLarge,
                    color = Color(0xFFDAE6D7), modifier = Modifier.weight(1f, fill = false))
                IconButton(onClick = { c.amountsHidden = !hidden }) {
                    Icon(painterResource(if (hidden) R.drawable.ph_eye_off else R.drawable.ph_eye),
                        walletText(if (hidden) "Show balances" else "Hide balances"),
                        modifier = Modifier.size(19.dp), tint = Color(0xFFDAE6D7))
                }
            }
            val spokenAmount = if (hidden) walletText("Balances hidden") else amounts.known.zec()
            val amount = if (hidden) MASK else compactZec(amounts.known)
            Row(Modifier.clearAndSetSemantics { contentDescription = spokenAmount },
                horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                Text(amount, style = MaterialTheme.typography.displaySmall,
                    fontSize = if (amount.length > 10) 29.sp else 40.sp,
                    fontWeight = FontWeight.SemiBold, letterSpacing = (-1.5).sp,
                    modifier = Modifier.alignByBaseline().weight(1f, fill = false))
                Text("ZEC", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Medium,
                    color = Color(0xFFDAE6D7), modifier = Modifier.alignByBaseline())
            }
            Row(Modifier.padding(top = 10.dp), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Icon(painterResource(if (amounts.current) R.drawable.ph_shield else R.drawable.ph_clock), null,
                    Modifier.size(16.dp), tint = if (amounts.current) MaterialTheme.colorScheme.tertiary else MaterialTheme.colorScheme.primary)
                Text(caption, modifier = Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelMedium)
                Icon(painterResource(R.drawable.ph_next), null, Modifier.size(13.dp))
            }
        }
    }
    if (c.syncError != null && c.snapshot == null) {
        ErrorText(c.syncError!!)
        OutlinedButton(onClick = c::resumeSync) { Text(walletText("Retry")) }
    }
}

@Composable
internal fun BalanceRow(
    @DrawableRes glyph: Int, label: String, subtitle: String, value: String, tint: Color,
    spokenValue: String = value, enabled: Boolean = true, open: () -> Unit,
) {
    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp))
        .clickable(enabled = enabled, role = Role.Button, onClick = open)
        .heightIn(min = 64.dp).padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(Modifier.size(38.dp).background(tint.copy(alpha = .12f), CircleShape), contentAlignment = Alignment.Center) {
            Icon(painterResource(glyph), null, Modifier.size(21.dp), tint = tint)
        }
        val stacked = LocalDensity.current.fontScale > 1.24f || value.length > 16
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(walletText(label), fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.titleSmall)
            if (subtitle.isNotBlank()) Text(walletText(subtitle), style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (stacked && value.isNotEmpty()) Text(value, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.clearAndSetSemantics { contentDescription = spokenValue })
        }
        if (!stacked && value.isNotEmpty()) Text(value, style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.SemiBold, modifier = Modifier.clearAndSetSemantics { contentDescription = spokenValue })
        Icon(painterResource(R.drawable.ph_next), null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
internal fun BalanceList(c: ZcashWalletController, overview: Boolean, open: (ZcashSection) -> Unit) {
    val amounts = c.balances
    val s = c.snapshot
    val mask = overview && c.amountsHidden
    val colors = MaterialTheme.colorScheme
    @Composable fun amount(value: Long?, fallback: String): String = when {
        value == null -> walletText(fallback)
        mask -> MASK
        overview -> compactZec(value) + " ZEC"
        else -> value.zec()
    }
    @Composable fun spoken(value: Long?, fallback: String) =
        if (mask || value == null) amount(value, fallback) else value.zec()
    val publicLabel = when {
        s == null -> "Loading…"
        c.syncError != null -> "Sync needs attention"
        c.paused -> "Paused"
        !s.transparentEnabled -> "Check balance"
        !amounts.current || !s.transparentSynced -> "Syncing"
        s.texRefunds.isNotEmpty() && !s.refundScanCurrent -> "Check status"
        else -> "Balance unavailable"
    }
    val bonsaiLabel = when {
        amounts.awaitingActivation -> "After NU8"
        c.bonsai.status?.pending?.let { c.hasConfirmedReceipt(it.txid) } == true -> "Refresh"
        c.bonsai.status?.pending?.unknown == true -> "Submission not confirmed"
        c.bonsai.status?.pending != null -> "Pending confirmation"
        c.bonsai.lastKnown != null -> "Refresh"
        else -> "Check balance"
    }
    Column {
        BalanceRow(R.drawable.ph_shield, "Shielded", "Private balance", amount(amounts.shielded, "—"),
            colors.tertiary, spoken(amounts.shielded, "—"), enabled = !c.busy) { open(ZcashSection.Shielded) }
        HorizontalDivider(Modifier.padding(start = 48.dp), color = colors.outlineVariant.copy(alpha = .5f))
        BalanceRow(R.drawable.ph_bonsai, "Bonsai", "Public · Post-quantum", amount(amounts.bonsai, bonsaiLabel),
            colors.primary, spoken(amounts.bonsai, bonsaiLabel), enabled = !c.busy) { open(ZcashSection.Bonsai) }
        HorizontalDivider(Modifier.padding(start = 48.dp), color = colors.outlineVariant.copy(alpha = .5f))
        BalanceRow(R.drawable.ph_public, "Legacy", "Transparent · public", amount(amounts.legacy, publicLabel),
            colors.onSurfaceVariant, spoken(amounts.legacy, publicLabel), enabled = !c.busy) { open(ZcashSection.PublicFunds) }
    }
}

@Composable
internal fun ZecSummary(c: ZcashWalletController, open: (ZcashSection) -> Unit) {
    val values = c.balances
    ZcashHeading(when {
        !values.current -> "Last known shielded balance"
        values.complete -> "Total Zcash"
        else -> "Known balance"
    })
    Text(values.known.zec(), style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
    if (!values.current) {
        Text(walletText(if (c.snapshot?.uncertainTx != null) "Check the transaction in Activity." else "Synchronization required"))
    } else if (!values.complete) {
        Text(walletText("Only checked balances are included. Choose a public balance to check it."),
            color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    BalanceList(c, false, open)
    ZcashFact("Available privately", values.spendable.zec())
    HorizontalDivider()
    Text(walletText("Synchronization details"), fontWeight = FontWeight.SemiBold)
    c.snapshot?.let { s ->
        ZcashFact("Birthday block", s.birthday.toString())
        s.height?.let { ZcashFact("Blocks scanned", if (s.tip == null) it.toString() else "$it / ${s.tip}") }
    }
    c.syncError?.let { ErrorText(it) }
    if (c.paused || c.syncError != null) {
        OutlinedButton(onClick = c::resumeSync) { Text(walletText("Resume synchronization")) }
    } else {
        TextButton(onClick = c::pauseSync) { Text(walletText("Pause synchronization")) }
    }
}

@Composable
internal fun ShieldedDetails(c: ZcashWalletController, open: (ZcashSection) -> Unit, onReview: () -> Unit) {
    val s = c.snapshot ?: return
    ZcashHeading("Shielded balance")
    Text(s.total.zec(), style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
    val available = c.balances.spendable
    Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
        shape = RoundedCornerShape(18.dp)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            AmountLine("Spendable now", available.zec())
            if (available != null && s.total != null && s.total > available) {
                AmountLine("Not yet available", (s.total - available).zec())
            }
        }
    }
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Button(onClick = { c.selectTransparentSource(false); open(ZcashSection.Send) }, enabled = !c.busy, modifier = Modifier.weight(1f)) {
            Text(walletText("Send"))
        }
        OutlinedButton(onClick = { open(ZcashSection.Receive) }, enabled = !c.busy, modifier = Modifier.weight(1f)) {
            Text(walletText("Receive"))
        }
    }
    Text(walletText("Shielded pools"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
    val pools = listOf("ironwood" to MaterialTheme.colorScheme.tertiary,
        "orchard" to MaterialTheme.colorScheme.primary, "sapling" to MaterialTheme.colorScheme.onSurfaceVariant)
    val showBar = s.total != null && s.total > 0 && pools.all { s.pools[it.first]?.let { units -> units in 0..s.total } == true } &&
        pools.sumOf { s.pools.getValue(it.first)!! } == s.total
    if (showBar) Row(Modifier.fillMaxWidth().height(8.dp).clip(CircleShape)) {
        pools.forEach { (pool, tint) ->
            val units = s.pools[pool] ?: return@forEach
            if (units > 0) Box(Modifier.fillMaxHeight().weight(units.toFloat()).background(tint))
        }
    }
    for ((pool, tint) in pools) {
        val total = s.pools[pool]
        Column {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Box(Modifier.size(9.dp).background(tint, CircleShape))
                AmountLine(pool.replaceFirstChar { it.uppercase() }, total.zec())
            }
            if (pool == "ironwood") {
                Text(walletText("Spendable now") + " · " + s.ironwoodSpendable.takeIf { c.balances.current }.zec(),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else if (total != null && total > 0) {
                TextButton(onClick = { c.prepareMigration(pool, onReview) },
                    enabled = !c.busy && s.synced && s.uncertainTx == null) { Text(walletText("Move to Ironwood…")) }
            }
        }
    }
    HorizontalDivider()
    BalanceRow(R.drawable.ph_bonsai, "Bonsai", "Add from shielded balance", "", MaterialTheme.colorScheme.primary,
        enabled = !c.busy) { open(ZcashSection.Bonsai) }
    TextButton(onClick = { open(ZcashSection.Assets) }) { Text(walletText("Synchronization details")) }
}

@Composable
internal fun AmountLine(label: String, amount: String) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Text(walletText(label), modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        Text(amount, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
    }
}

