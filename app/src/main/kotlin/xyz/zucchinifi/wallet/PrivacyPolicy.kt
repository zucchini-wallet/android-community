package xyz.zucchinifi.wallet

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

private const val POLICY_URL = "https://zucchinifi.xyz/privacy/"

internal fun openPrivacyPolicy(open: (String) -> Unit): Boolean = try {
    open(POLICY_URL)
    true
} catch (_: RuntimeException) {
    // A browser can be missing or blocked by device policy.
    false
}

@Composable
internal fun PrivacyPolicyLink(enabled: Boolean = true) {
    val browser = LocalUriHandler.current
    var failed by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().clickable(enabled = enabled, role = Role.Button,
        onClickLabel = stringResource(R.string.open_in_browser)) {
            failed = !openPrivacyPolicy(browser::openUri)
        }.heightIn(min = 48.dp).padding(vertical = 13.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(R.string.privacy_policy), Modifier.weight(1f))
        Text("↗", Modifier.clearAndSetSemantics {}, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (failed) SelectionContainer {
        Text(stringResource(R.string.privacy_policy_unavailable, POLICY_URL), color = MaterialTheme.colorScheme.error,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
    }
}
