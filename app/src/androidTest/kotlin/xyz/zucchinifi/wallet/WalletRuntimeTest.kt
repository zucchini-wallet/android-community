package xyz.zucchinifi.wallet

import android.content.ContextWrapper
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import java.io.File

@RunWith(AndroidJUnit4::class)
class WalletRuntimeTest {
    @get:Rule val directory = TemporaryFolder()
    private val words = List(11) { "abandon" }.plus("about").joinToString(" ")
    private val parent get() = InstrumentationRegistry.getInstrumentation().targetContext
    private fun context() = object : ContextWrapper(parent) { override fun getNoBackupFilesDir(): File = directory.root }
    @Test fun priorWalletDefaultsToTestnetAndReopeningPreservesTheNetworkWallets() {
        val runtime = WalletRuntime(context())
        assertEquals("testnet", runtime.network())
        val test = runtime.open(words, "testnet", JSONObject())
        try {
            assertEquals(WalletEngine.address(words), test.address)
            assertEquals(280000, NativeBridge.call("status", JSONObject().put("sessionId",test.id)).getInt("birthdayHeight"))
        } finally { WalletRuntime.close(test.id) }
        val main = runtime.open(words, "mainnet", JSONObject().put("mainnet",3500000))
        try {
            assertTrue(main.address.startsWith("u1"))
            assertNotEquals(test.address, main.address)
            runtime.select("mainnet")
            assertEquals("mainnet", WalletRuntime(context()).network())
        } finally { WalletRuntime.close(main.id) }
        val testAgain = runtime.open(words, "testnet", JSONObject().put("testnet",3000000))
        try {
            assertEquals(test.address, testAgain.address)
            assertEquals(280000, NativeBridge.call("status", JSONObject().put("sessionId",testAgain.id)).getInt("birthdayHeight"))
        } finally { WalletRuntime.close(testAgain.id) }
    }
    @Test fun contactsAreEncryptedAndIsolatedBetweenNetworks() {
        val runtime = WalletRuntime(context())
        val active = runtime.open(words, "testnet", JSONObject())
        try {
            val book = WalletContactBook(context(), "testnet",active.fingerprint)
            val entry = WalletContact("Synthetic receiver",active.address)
            book.save(listOf(entry))
            assertEquals(listOf(entry),book.load())
            assertTrue(WalletContactBook(context(), "mainnet",active.fingerprint).load().isEmpty())
            val data = File(directory.root, "accounts/testnet-${active.fingerprint}.contacts").readBytes()
            assertFalse(data.toString(Charsets.ISO_8859_1).contains(entry.address))
            assertFalse(data.toString(Charsets.ISO_8859_1).contains(entry.name))
        } finally { WalletRuntime.close(active.id) }
    }
    @Test fun sharedLanguageCatalogsMatchApple() {
        assertEquals("Empfangen", translations(parent, "de").getString("Receive"))
        assertEquals("Enviar", translations(parent, "es").getString("Send"))
        walletLanguages.keys.filter { it.isNotBlank() }.forEach {
            assertTrue(translations(parent, it).length() > 100)
        }
    }
    @Test fun standardPaymentUriTargetsWalletOnly() {
        val intent = android.content.Intent(android.content.Intent.ACTION_VIEW,android.net.Uri.parse("zcash:fixture"))
            .addCategory(android.content.Intent.CATEGORY_BROWSABLE).setPackage(parent.packageName)
        assertEquals(listOf(MainActivity::class.java.name), parent.packageManager.queryIntentActivities(intent, 0).map { it.activityInfo.name })
    }
}
