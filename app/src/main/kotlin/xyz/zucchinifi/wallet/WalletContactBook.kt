package xyz.zucchinifi.wallet

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal data class WalletContact(val name: String, val address: String)
internal class WalletContactBook(context: Context, network: String, fingerprint: String) {
    private val file = AtomicFile(File(context.noBackupFilesDir, "accounts/$network-$fingerprint.contacts"))
    private val scope = "$network/$fingerprint".toByteArray()
    private val alias = "zucchini.contacts.$fingerprint"
    private fun key(create: Boolean): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val existing = store.getKey(alias, null) as? SecretKey
        if (existing != null) return existing
        check(create)
        val params = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256).build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run { init(params); generateKey() }
    }
    fun load(): List<WalletContact> {
        val bytes = try { file.readFully() } catch (_: java.io.FileNotFoundException) { return emptyList() }
        require(bytes.size in 28..262144)
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.DECRYPT_MODE, key(false), GCMParameterSpec(128, bytes, 0, 12))
        c.updateAAD(scope)
        val array = JSONArray(c.doFinal(bytes, 12, bytes.size - 12).toString(Charsets.UTF_8))
        return List(array.length()) { array.getJSONObject(it).run { WalletContact(getString("name"),getString("address")) } }
    }
    fun save(entries: List<WalletContact>) {
        require(entries.size <= 256)
        val array = JSONArray()
        entries.forEach { require(it.name.isNotBlank() && it.name.length <= 80 && it.address.length in 1..512)
            array.put(JSONObject().put("name",it.name).put("address",it.address)) }
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.ENCRYPT_MODE, key(true))
        c.updateAAD(scope)
        val encrypted = c.doFinal(array.toString().toByteArray())
        val stream = file.startWrite()
        try { stream.write(c.iv); stream.write(encrypted); file.finishWrite(stream) }
        catch (e: Exception) { file.failWrite(stream); throw e }
    }
}
