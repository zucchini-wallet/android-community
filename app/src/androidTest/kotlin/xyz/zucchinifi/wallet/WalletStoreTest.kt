package xyz.zucchinifi.wallet

import android.app.KeyguardManager
import android.os.Build
import android.os.SystemClock
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.KeyInfo
import android.security.keystore.UserNotAuthenticatedException
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.filters.SdkSuppress
import androidx.annotation.RequiresApi
import java.io.File
import java.io.IOException
import java.security.KeyStore
import java.util.UUID
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.SecretKeyFactory
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeNoException
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class WalletStoreTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val alias = "zucchini.test.instrumentation." + UUID.randomUUID()
    private val directory = File(context.noBackupFilesDir, alias)
    private val record = File(directory, "testnet-wallet.v1")
    private val store = WalletStore(directory, alias)
    private val keys get() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    private val fixture = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"

    @Before fun setup() {
        assertTrue(directory.mkdir())
    }

    @After fun cleanup() {
        keys.deleteEntry(alias)
        keys.deleteEntry("$alias.v2")
        directory.deleteRecursively()
    }

    @Test fun missingWalletIsNeverImplicitlyInitializedByUnlock() {
        assertFalse(store.hasWallet)
        assertFalse(store.supportsBiometricUnlock())
        assertThrows(IllegalStateException::class.java) { store.unlock() }
        assertFalse(store.hasWallet)
        assertFalse(keys.containsAlias(alias))
    }

    @Test fun unreadableWalletBlocksReplacementEvenWhenItsKeyIsMissing() {
        // Correct header and size but no associated Keystore key.
        val original = ByteArray(64).also { it[0] = 1 }
        record.writeBytes(original)
        assertTrue(store.hasWallet)
        assertThrows(IllegalStateException::class.java) { store.unlock() }
        assertThrows(IllegalStateException::class.java) { store.create(fixture) }
        assertFalse(keys.containsAlias(alias))
        assertArrayEquals(original, record.readBytes())
    }

    @Test fun credentialProtectedRoundTripAndTamperDetection() {
        assumeTrue("Configure a test device credential first", context.getSystemService(KeyguardManager::class.java).isDeviceSecure)
        try {
            store.create(fixture)
        } catch (e: UserNotAuthenticatedException) {
            assertFalse(store.hasWallet)
            assumeNoException("Confirm the device credential immediately before running this case", e)
        }
        val key = keys.getKey(alias, null) as SecretKey
        val info = SecretKeyFactory.getInstance("AES", "AndroidKeyStore").getKeySpec(key, KeyInfo::class.java) as KeyInfo
        assertTrue(info.isUserAuthenticationRequired)
        assertNull(key.encoded)

        val reopened = WalletStore(directory, alias)
        assertTrue(reopened.hasWallet)
        assertTrue(reopened.unlock() == fixture)
        val saved = record.readBytes()
        assertFalse(String(saved, Charsets.ISO_8859_1).contains(fixture))
        assertThrows(IllegalStateException::class.java) { reopened.create(fixture) }
        assertArrayEquals(saved, record.readBytes())

        saved[saved.lastIndex] = (saved.last().toInt() xor 1).toByte()
        record.writeBytes(saved)
        assertThrows(AEADBadTagException::class.java) { reopened.unlock() }
        assertThrows(IllegalStateException::class.java) { reopened.create(fixture) }
    }

    // Reproduce the envelope written by alpha.1/alpha.2 independently of WalletStore.
    @RequiresApi(Build.VERSION_CODES.R)
    private fun legacyKey(authSeconds: Int): SecretKey {
        val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setUserAuthenticationRequired(true)
            .setUserAuthenticationParameters(authSeconds, KeyProperties.AUTH_DEVICE_CREDENTIAL)
            .build()
        return KeyGenerator.getInstance("AES", "AndroidKeyStore").run { init(spec); generateKey() }
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private fun writeLegacyFixture() {
        assumeTrue(context.getSystemService(KeyguardManager::class.java).isDeviceSecure)
        val key = legacyKey(30)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        try {
            cipher.init(Cipher.ENCRYPT_MODE, key)
        } catch (e: UserNotAuthenticatedException) {
            assumeNoException("Confirm the test device PIN immediately before this case", e)
        }
        cipher.updateAAD("xyz.zucchinifi.wallet/testnet/mnemonic/v1".toByteArray(Charsets.US_ASCII))
        record.writeBytes(byteArrayOf(1) + cipher.iv + cipher.doFinal(fixture.toByteArray()))
    }

    @Test @SdkSuppress(minSdkVersion = 30)
    fun verifiedMigrationPreservesLegacyAddressAndIsIdempotent() {
        writeLegacyFixture()
        val originalAddress = WalletEngine.address(store.unlock())
        assertFalse(store.supportsBiometricUnlock())

        store.enableBiometricUnlock()
        val reopened = WalletStore(directory, alias)
        assertTrue(reopened.supportsBiometricUnlock())
        assertEquals(originalAddress, WalletEngine.address(reopened.unlock()))
        assertFalse(keys.containsAlias(alias))
        val key = keys.getKey("$alias.v2", null) as SecretKey
        val info = SecretKeyFactory.getInstance("AES", "AndroidKeyStore").getKeySpec(key, KeyInfo::class.java) as KeyInfo
        assertTrue(info.isUserAuthenticationRequired)
        assertEquals(KeyProperties.AUTH_DEVICE_CREDENTIAL or KeyProperties.AUTH_BIOMETRIC_STRONG, info.userAuthenticationType)
        assertNull(key.encoded)
        val saved = record.readBytes()
        reopened.enableBiometricUnlock()
        assertArrayEquals(saved, record.readBytes())
        assertThrows(IllegalStateException::class.java) { reopened.create(fixture, true) }
        saved[saved.lastIndex] = (saved.last().toInt() xor 1).toByte()
        record.writeBytes(saved)
        assertThrows(AEADBadTagException::class.java) { reopened.unlock() }
    }

    @Test @SdkSuppress(minSdkVersion = 30)
    fun interruptedStageLeavesLegacyWalletUsableForRetry() {
        writeLegacyFixture()
        val saved = record.readBytes()
        // A file-system failure while staging must leave the old record and key intact.
        val pending = File(directory, "testnet-wallet.pending")
        assertTrue(pending.mkdir())
        assertThrows(IOException::class.java) { store.enableBiometricUnlock() }
        assertArrayEquals(saved, record.readBytes())
        assertTrue(keys.containsAlias(alias))
        assertTrue(store.unlock() == fixture)
        if (pending.exists()) assertTrue(pending.delete())
        store.enableBiometricUnlock()
        assertTrue(store.supportsBiometricUnlock())
        assertTrue(store.unlock() == fixture)
    }

    @Test @SdkSuppress(minSdkVersion = 30)
    fun staleDeviceCredentialCannotStartMigrationOrCreateAReplacementKey() {
        assumeTrue(context.getSystemService(KeyguardManager::class.java).isDeviceSecure)
        legacyKey(1)
        val original = ByteArray(64).also { it[0] = 1 }
        record.writeBytes(original)
        // Only this isolated test key uses a 1s validity. No device settings are changed.
        SystemClock.sleep(2100)
        val failure = assertThrows(Exception::class.java) { store.enableBiometricUnlock() }
        assertEquals(WalletAccessFailure.AUTHENTICATION_REQUIRED,
            WalletAccessFailure.classify(failure, saving = false, hasWallet = true))
        assertArrayEquals(original, record.readBytes())
        assertTrue(keys.containsAlias(alias))
        assertFalse(keys.containsAlias("$alias.v2"))
    }

    @Test @SdkSuppress(minSdkVersion = 30)
    fun strongBiometricCreationUsesItsOwnSlotKey() {
        assumeTrue(context.getSystemService(KeyguardManager::class.java).isDeviceSecure)
        try {
            store.create(fixture, allowStrongBiometric = true)
        } catch (e: UserNotAuthenticatedException) {
            assertFalse(store.hasWallet)
            assumeNoException("Confirm the test device PIN immediately before this case", e)
        }
        assertTrue(store.supportsBiometricUnlock())
        assertTrue(store.unlock() == fixture)
        assertFalse(keys.containsAlias(alias))
        assertTrue(keys.containsAlias("$alias.v2"))
    }

    @Test fun damagedHeadersDoNotSelectBiometricUnlockOrPermitReplacement() {
        record.writeBytes(byteArrayOf(2))
        assertFalse(store.supportsBiometricUnlock())
        val original = ByteArray(64).also { it[0] = 3 }
        record.writeBytes(original)
        assertFalse(store.supportsBiometricUnlock())
        assertThrows(IllegalStateException::class.java) { store.unlock() }
        assertThrows(IllegalStateException::class.java) { store.create(fixture, true) }
        assertArrayEquals(original, record.readBytes())
    }
}
