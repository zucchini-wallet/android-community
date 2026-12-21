// SPDX-License-Identifier: Apache-2.0
package xyz.zucchinifi.wallet

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Local, scrollable license text, with no browser or network dependency. */
@Composable
internal fun OpenSourceNotices(back: () -> Unit) {
    val assets = LocalContext.current.assets
    val chunks by produceState<List<String>?>(null, assets) {
        value = withContext(Dispatchers.IO) {
            listOf("NOTICE", "Apache-2.0.txt", "phosphor-icons.txt", "THIRD_PARTY_NOTICES.txt").flatMap { file ->
                assets.open("licenses/$file").bufferedReader().use { reader ->
                    reader.readLines().chunked(24) { lines -> lines.joinToString("\n") }
                }
            }
        }
    }
    Column(Modifier.fillMaxSize().padding(horizontal = 20.dp)) {
        TextButton(onClick = back) { Text(walletText("Back to settings")) }
        Text(walletText("Open source licenses"), style = MaterialTheme.typography.headlineMedium)
        val notices = chunks
        if (notices == null) {
            LinearProgressIndicator(Modifier.fillMaxWidth().padding(vertical = 16.dp))
        } else {
            LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(vertical = 16.dp)) {
                items(notices) { Text(it, style = MaterialTheme.typography.bodySmall) }
            }
        }
    }
}
