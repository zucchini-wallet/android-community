package xyz.zucchinifi.wallet

import android.graphics.Bitmap
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.google.zxing.BarcodeFormat
import com.google.zxing.MultiFormatWriter

private val Pine = Color(0xFF111A14)
private val SurfaceGreen = Color(0xFF1C2119)
private val Ink = Color(0xFFF2F4EC)
private val Muted = Color(0xFFA5ACA0)
private val Gold = Color(0xFFF3CE54)
private val Outline = Color(0xFF3C493E)
internal val scheme = darkColorScheme(
    primary = Gold, onPrimary = Pine, primaryContainer = Color(0xFF3A3520), onPrimaryContainer = Gold,
    secondary = Gold, onSecondary = Pine, secondaryContainer = Color(0xFF32382B), onSecondaryContainer = Ink,
    tertiary = Color(0xFF82D9A1), onTertiary = Pine,
    background = Pine, onBackground = Ink, surface = Pine, onSurface = Ink, surfaceTint = Gold,
    surfaceDim = Pine, surfaceBright = Color(0xFF343C31), surfaceVariant = SurfaceGreen, onSurfaceVariant = Muted,
    surfaceContainerLowest = Color(0xFF0D150F), surfaceContainerLow = Color(0xFF171E17),
    surfaceContainer = SurfaceGreen, surfaceContainerHigh = Color(0xFF232A20),
    surfaceContainerHighest = Color(0xFF30382C), outline = Color(0xFF73816F), outlineVariant = Outline,
    error = Color(0xFFFFB4A3), onError = Color(0xFF3B0901),
    errorContainer = Color(0xFF48241E), onErrorContainer = Color(0xFFFFDAD1),
)
private val card = RoundedCornerShape(20.dp)
private val privateKeyboard = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password)

@Composable
internal fun WalletScreen(
    network: String, chooseNetwork: (String) -> Unit, birthday: String, changeBirthday: (String) -> Unit,
    chooseBackup: () -> Unit, hasBackup: Boolean, decryptBackup: (String) -> Unit,
    page: WalletPage, phrase: String, positions: List<Int>,
    error: String, screenLockRequired: Boolean, onSecuritySettings: () -> Unit,
    busy: Boolean, onCreate: () -> Unit, onRestore: () -> Unit,
    onPhrase: (String) -> Unit, onContinueBackup: () -> Unit, onVerify: (List<String>) -> Unit,
    onConfirmRestore: () -> Unit, onUnlock: () -> Unit,
    offerBiometric: Boolean, onEnableBiometric: () -> Unit, onBack: () -> Unit,
) {
    val focus = LocalFocusManager.current
    BackHandler(enabled = page in setOf(WalletPage.Backup, WalletPage.Verify, WalletPage.Restore)) { onBack() }
    MaterialTheme(colorScheme = scheme) {
        Surface(modifier = Modifier.fillMaxSize()) {
            Box(Modifier.fillMaxSize().safeDrawingPadding().imePadding(), contentAlignment = Alignment.TopCenter) {
                key(page) {
                    Column(
                        modifier = Modifier.widthIn(max = 520.dp).fillMaxSize().padding(horizontal = 24.dp),
                    ) {
                        Row(Modifier.fillMaxWidth().heightIn(min = 64.dp), verticalAlignment = Alignment.CenterVertically) {
                            if (page != WalletPage.Welcome && page != WalletPage.Locked) {
                                Image(painterResource(R.drawable.zucchini_logo), null, Modifier.size(28.dp))
                                Spacer(Modifier.width(8.dp))
                            }
                            Text(stringResource(R.string.app_name), fontSize = 21.sp, fontWeight = FontWeight.Bold)
                            Spacer(Modifier.weight(1f))
                            if (page != WalletPage.Welcome) Text(
                                walletText(if (network == "mainnet") "Mainnet" else "Testnet"), color = Gold, fontSize = 14.sp, fontWeight = FontWeight.SemiBold,
                                modifier = Modifier.clip(CircleShape).background(SurfaceGreen)
                                    .padding(horizontal = 14.dp, vertical = 6.dp),
                            )
                        }
                        var reveal by remember { mutableStateOf(false) }
                        var first by remember { mutableStateOf("") }
                        var second by remember { mutableStateOf("") }
                        Column(
                            modifier = Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())
                                .padding(vertical = 18.dp),
                            verticalArrangement = Arrangement.spacedBy(16.dp,
                                if (page == WalletPage.Locked) Alignment.CenterVertically else Alignment.Top),
                            horizontalAlignment = if (page == WalletPage.Locked) Alignment.CenterHorizontally else Alignment.Start,
                        ) {
                            when (page) {
                                WalletPage.Welcome -> {
                                    BrandMark()
                                    Title(stringResource(R.string.welcome_title))
                                    Caption(stringResource(R.string.welcome_body))
                                    Text(walletText("Wallet network"), fontWeight = FontWeight.SemiBold)
                                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                                        supportedNetworks.forEach { n -> FilterChip(selected = network == n,
                                            onClick = { chooseNetwork(n) }, enabled = !busy,
                                            label = { Text(walletText(if (n == "mainnet") "Mainnet" else "Testnet")) }) }
                                    }
                                    PrivacyPolicyLink(enabled = !busy)
                                }
                                WalletPage.Backup -> {
                                    Title(stringResource(R.string.backup_title))
                                    Caption(stringResource(R.string.backup_body))
                                    if (reveal) WordGrid(phrase) else {
                                        OutlinedButton(onClick = { reveal = true }) { Text(stringResource(R.string.reveal_recovery_words)) }
                                    }
                                }
                                WalletPage.Verify -> {
                                    Title(stringResource(R.string.verify_title))
                                    Caption(stringResource(R.string.verify_body))
                                    if (positions.size == 2) {
                                        SecretField(first, { first = it }, stringResource(R.string.recovery_word_label, positions[0] + 1), singleLine = true)
                                        SecretField(second, { second = it }, stringResource(R.string.recovery_word_label, positions[1] + 1), singleLine = true)
                                    }
                                }
                                WalletPage.Restore -> {
                                    Title(stringResource(R.string.restore_title))
                                    Caption(stringResource(R.string.restore_body))
                                    if (hasBackup) {
                                        var password by remember { mutableStateOf("") }
                                        SecretField(password, { if (it.length <= 1024) password = it }, walletText("Backup password"), singleLine = true)
                                        OutlinedButton(onClick = { decryptBackup(password); password = "" }, enabled = !busy && password.isNotEmpty()) {
                                            Text(walletText("Restore encrypted backup"))
                                        }
                                    } else {
                                        SecretField(phrase, onPhrase, stringResource(R.string.recovery_phrase), visible = reveal, singleLine = false)
                                        TextButton(onClick = { reveal = !reveal }) { Text(stringResource(if (reveal) R.string.hide_words else R.string.show_words)) }
                                        TextButton(onClick = chooseBackup, enabled = !busy) { Text(walletText("Use an encrypted backup file")) }
                                    }
                                    OutlinedTextField(value = birthday, onValueChange = changeBirthday, singleLine = true,
                                        label = { Text(walletText("Recovery start block · optional")) },
                                        supportingText = { Text(walletText("Use a block from before your first payment. Leave blank if you’re unsure. A later block can hide older funds.")) },
                                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
                                }
                                WalletPage.Confirm -> {
                                    Title(stringResource(R.string.confirm_lock_title))
                                    Caption(stringResource(R.string.confirm_lock_body))
                                }
                                WalletPage.Locked -> {
                                    BrandMark()
                                    Text(walletText("Welcome back."), fontWeight = FontWeight.Bold,
                                        fontSize = 36.sp, lineHeight = 42.sp, letterSpacing = (-1).sp,
                                        textAlign = TextAlign.Center, modifier = Modifier.semantics { heading() })
                                    Text(stringResource(R.string.unlock_body), color = Muted, fontSize = 16.sp,
                                        lineHeight = 23.sp, textAlign = TextAlign.Center)
                                }
                                WalletPage.Ready -> Unit
                            }

                        }
                        Column(Modifier.fillMaxWidth().padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            if (error.isNotEmpty()) {
                                Text(error, color = scheme.error,
                                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                                if (screenLockRequired) {
                                    OutlinedButton(onClick = onSecuritySettings) {
                                        Text(stringResource(R.string.open_security_settings))
                                    }
                                }
                            }
                            when (page) {
                                WalletPage.Welcome -> {
                                    Action(stringResource(if (busy) R.string.creating_wallet else R.string.create_wallet), !busy, onCreate)
                                    Secondary(stringResource(R.string.restore_wallet), !busy, onRestore)
                                }
                                WalletPage.Backup -> {
                                    Action(stringResource(R.string.confirm_backup), reveal && !busy, onContinueBackup)
                                    Secondary(stringResource(R.string.back), !busy, onBack)
                                }
                                WalletPage.Verify -> {
                                    Action(stringResource(if (busy) R.string.saving_wallet else R.string.protect_wallet), !busy && first.isNotBlank() && second.isNotBlank()) {
                                        focus.clearFocus()
                                        onVerify(listOf(first, second))
                                    }
                                    Secondary(stringResource(R.string.back), !busy, onBack)
                                }
                                WalletPage.Restore -> {
                                    Action(stringResource(if (busy) R.string.checking_phrase else R.string.restore_wallet), !busy && phrase.isNotBlank()) {
                                        focus.clearFocus()
                                        onConfirmRestore()
                                    }
                                    Secondary(stringResource(R.string.back), !busy, onBack)
                                }
                                WalletPage.Locked -> {
                                    Action(stringResource(if (busy) R.string.unlocking_wallet else R.string.unlock_wallet), !busy, onUnlock)
                                    if (offerBiometric) Secondary(stringResource(R.string.enable_biometric), !busy, onEnableBiometric)
                                }
                                WalletPage.Ready -> Unit
                                WalletPage.Confirm -> Unit
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun BrandMark() {
    Image(painterResource(R.drawable.zucchini_logo), null, Modifier.size(72.dp))
}

@Composable
private fun Title(text: String) {
    Text(text, fontSize = 34.sp, lineHeight = 38.sp, fontWeight = FontWeight.Bold,
        letterSpacing = (-1).sp, modifier = Modifier.semantics { heading() })
}

@Composable
private fun Caption(text: String) = Text(text, color = Muted, fontSize = 16.sp, lineHeight = 23.sp)

@Composable
private fun Action(label: String, enabled: Boolean, act: () -> Unit) {
    Button(onClick = act, enabled = enabled, modifier = Modifier.fillMaxWidth().heightIn(min = 54.dp),
        shape = RoundedCornerShape(16.dp)) { Text(label, fontWeight = FontWeight.Bold, fontSize = 16.sp) }
}

@Composable
private fun Secondary(label: String, enabled: Boolean, act: () -> Unit) {
    TextButton(onClick = act, enabled = enabled, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text(label) }
}

@Composable
private fun SecretField(value: String, change: (String) -> Unit, label: String, singleLine: Boolean, visible: Boolean = false) {
    OutlinedTextField(
        value = value, onValueChange = change, label = { Text(label) },
        modifier = Modifier.fillMaxWidth(), singleLine = singleLine, minLines = if (singleLine) 1 else 3,
        keyboardOptions = privateKeyboard, shape = RoundedCornerShape(12.dp),
        visualTransformation = if (visible) VisualTransformation.None else PasswordVisualTransformation(),
    )
}

@Composable
private fun WordGrid(phrase: String) {
    val words = remember(phrase) { phrase.split(' ') }
    CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Ltr) {
    BoxWithConstraints(Modifier.fillMaxWidth()) {
    val columns = if (maxWidth.value / LocalDensity.current.fontScale >= 375) 3 else 2
    Column(Modifier.fillMaxWidth().background(SurfaceGreen, card).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        words.chunked(columns).forEachIndexed { row, pair ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                pair.forEachIndexed { col, word ->
                    Row(Modifier.weight(1f).semantics(mergeDescendants = true) {}, verticalAlignment = Alignment.CenterVertically) {
                        Text(stringResource(R.string.recovery_word_index, row * columns + col + 1), color = Muted, fontSize = 13.sp, modifier = Modifier.width(24.dp))
                        Text(word, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                    }
                }
            }
        }
    }
}

}
}

internal fun addressQr(address: String): Bitmap {
    val code = MultiFormatWriter().encode(address, BarcodeFormat.QR_CODE, 480, 480)
    val pixels = IntArray(code.width * code.height) { i ->
        if (code[i % code.width, i / code.width]) android.graphics.Color.BLACK else android.graphics.Color.WHITE
    }
    return Bitmap.createBitmap(pixels, code.width, code.height, Bitmap.Config.ARGB_8888)
}

