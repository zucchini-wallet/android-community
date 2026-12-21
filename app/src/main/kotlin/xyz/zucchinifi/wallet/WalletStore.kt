package xyz.zucchinifi.wallet

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.system.Os
import android.system.OsConstants
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.RandomAccessFile
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal class WalletStore internal constructor(
    private val directory: File,
    private val alias: String,
) {
    constructor(context: Context) : this(context.noBackupFilesDir, "zucchini.testnet.mnemonic.v1")

    private val record = File(directory, "testnet-wallet.v1")
    val hasWallet: Boolean get() = record.exists()

    /** Picks the prompt policy only. Unlock authenticates the complete encrypted record. */
    fun supportsBiometricUnlock(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R || record.length() !in RECORD_SIZE) return false
        return try {
            record.inputStream().use { it.read() == BIOMETRIC_FORMAT }
        } catch (_: IOException) {
            false
        }
    }

    /** Call off the UI thread after confirmation with the corresponding Android authenticator. */
    fun create(phrase: String, allowStrongBiometric: Boolean = false, beforeSave: () -> Unit = {}) = withWalletLock {
        require(phrase.isNotBlank() && phrase.length <= MAX_PHRASE_BYTES)
        check(!hasWallet) { "A wallet is already stored on this device." }
        val format = if (allowStrongBiometric && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            BIOMETRIC_FORMAT
        } else {
            LEGACY_FORMAT
        }
        val plaintext = phrase.toByteArray(Charsets.UTF_8)
        try {
            require(plaintext.size <= MAX_PHRASE_BYTES)
            beforeSave()
            writeVerifiedRecord(plaintext, format)
        } finally {
            plaintext.fill(0)
        }
    }

    /** The existing PIN-bound key must authorize the migration. An existing v2 record is left intact. */
    fun enableBiometricUnlock(): Unit = withWalletLock {
        check(Build.VERSION.SDK_INT >= Build.VERSION_CODES.R)
        val bytes = readRecord(record)
        val plaintext = decrypt(bytes)
        try {
            if (bytes[0].toInt() == BIOMETRIC_FORMAT) return@withWalletLock
            writeVerifiedRecord(plaintext, BIOMETRIC_FORMAT)
        } finally {
            plaintext.fill(0)
        }
        // The independently verified replacement and its directory entry are now durable.
        // A crash or cleanup error can leave an unused key, but never requires a new wallet.
        try {
            keyStore().deleteEntry(alias)
        } catch (_: GeneralSecurityException) {
            // No code uses this alias for a v2 record.
        } catch (_: IOException) {
            // The committed wallet already uses the v2 alias.
        }
    }

    fun unlock(): String = withWalletLock {
        val plaintext = decrypt(readRecord(record))
        try {
            String(plaintext, Charsets.UTF_8)
        } finally {
            plaintext.fill(0)
        }
    }

    fun remove(afterAuthorization: () -> Unit) = withWalletLock {
        decrypt(readRecord(record)).fill(0)
        afterAuthorization()
        check(record.delete()) { "Could not remove the encrypted recovery phrase." }
        for (key in listOf(alias, keyAlias(BIOMETRIC_FORMAT))) keyStore().deleteEntry(key)
    }

    private fun <T> withWalletLock(action: () -> T): T = synchronized(processLock) {
        RandomAccessFile(File(directory, "testnet-wallet.lock"), "rw").use { lockFile ->
            lockFile.channel.lock().use { action() }
        }
    }

    private fun readRecord(file: File): ByteArray {
        check(file.length() in RECORD_SIZE) { "Wallet record is unavailable." }
        val bytes = file.readBytes()
        check(bytes[0].toInt() == LEGACY_FORMAT || bytes[0].toInt() == BIOMETRIC_FORMAT) {
            "Unrecognized wallet record."
        }
        return bytes
    }

    private fun decrypt(bytes: ByteArray): ByteArray {
        val format = bytes[0].toInt()
        val key = keyStore().getKey(keyAlias(format), null) as? SecretKey ?: error("Wallet key is unavailable.")
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BYTES * 8, bytes, 1, IV_BYTES))
        cipher.updateAAD(contextFor(format))
        return cipher.doFinal(bytes, HEADER_BYTES, bytes.size - HEADER_BYTES)
    }

    private fun writeVerifiedRecord(plaintext: ByteArray, format: Int) {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, newKey(format))
        cipher.updateAAD(contextFor(format))
        val iv = cipher.iv
        check(iv.size == IV_BYTES)
        val ciphertext = cipher.doFinal(plaintext)
        val pending = File(directory, "testnet-wallet.pending")
        try {
            FileOutputStream(pending).use { out ->
                out.write(format)
                out.write(iv)
                out.write(ciphertext)
                out.fd.sync()
            }
            val reopened = decrypt(readRecord(pending))
            try {
                check(MessageDigest.isEqual(plaintext, reopened)) { "Stored wallet could not be verified." }
            } finally {
                reopened.fill(0)
            }
            Os.rename(pending.path, record.path)
            val dirFd = Os.open(directory.path, OsConstants.O_RDONLY, 0)
            try {
                Os.fsync(dirFd)
            } finally {
                Os.close(dirFd)
            }
        } finally {
            pending.delete()
        }
    }

    private fun keyAlias(format: Int) = if (format == LEGACY_FORMAT) alias else "${alias}.v2"
    private fun contextFor(format: Int) = if (format == LEGACY_FORMAT) LEGACY_CONTEXT else BIOMETRIC_CONTEXT
    private fun keyStore() = KeyStore.getInstance(KEYSTORE).apply { load(null) }

    @Suppress("DEPRECATION")
    private fun newKey(format: Int): SecretKey {
        val spec = KeyGenParameterSpec.Builder(keyAlias(format), KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setUserAuthenticationRequired(true)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val authenticators = if (format == BIOMETRIC_FORMAT) {
                KeyProperties.AUTH_DEVICE_CREDENTIAL or KeyProperties.AUTH_BIOMETRIC_STRONG
            } else {
                KeyProperties.AUTH_DEVICE_CREDENTIAL
            }
            spec.setUserAuthenticationParameters(AUTH_SECONDS, authenticators)
        } else {
            spec.setUserAuthenticationValidityDurationSeconds(AUTH_SECONDS)
        }
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE).run {
            init(spec.build())
            generateKey()
        }
    }

    private companion object {
        val processLock = Any()
        const val LEGACY_FORMAT = 1
        const val BIOMETRIC_FORMAT = 2
        const val IV_BYTES = 12
        const val HEADER_BYTES = 1 + IV_BYTES
        const val TAG_BYTES = 16
        const val MAX_PHRASE_BYTES = 512
        const val AUTH_SECONDS = 30
        const val KEYSTORE = "AndroidKeyStore"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        val RECORD_SIZE = (HEADER_BYTES + TAG_BYTES + 1L)..(HEADER_BYTES + TAG_BYTES + MAX_PHRASE_BYTES).toLong()
        val LEGACY_CONTEXT = "xyz.zucchinifi.wallet/testnet/mnemonic/v1".toByteArray(Charsets.US_ASCII)
        val BIOMETRIC_CONTEXT = "xyz.zucchinifi.wallet/testnet/mnemonic/v2".toByteArray(Charsets.US_ASCII)
    }
}
