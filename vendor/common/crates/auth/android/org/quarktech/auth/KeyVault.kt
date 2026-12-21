package org.quarktech.auth

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * 網站金鑰（qtk_）存在手機上：AES-GCM 加密，鑰匙在 Android Keystore 的 [alias]，密文和 IV 放 SharedPreferences [prefs]。
 * 跟 Rust 的 common-auth（登入拿金鑰）放一起，qt-app 和 Nook 共用（#311）：gradle 把 crates/auth/android 加進 java.srcDir。
 * 每支 App 的 Keystore 和 SharedPreferences 本來就分開，alias、prefs 用預設的也不會互相讀到。
 */
class KeyVault(private val alias: String = "qt-key", private val prefs: String = "key") {
    private fun aes(create: Boolean): SecretKey? {
        val ks = java.security.KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(alias, null) as? SecretKey)?.let { return it }
        if (!create) return null
        val g = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        g.init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build())
        return g.generateKey()
    }

    /** 存著的金鑰；沒設、打不開、不是 qtk_ 開頭是 null */
    fun key(ctx: Context): String? = try {
        val p = ctx.getSharedPreferences(prefs, Context.MODE_PRIVATE)
        val iv = p.getString("iv", null); val ct = p.getString("ct", null); val k = aes(false)
        if (iv == null || ct == null || k == null) null
        else Cipher.getInstance("AES/GCM/NoPadding").run {
            init(Cipher.DECRYPT_MODE, k, GCMParameterSpec(128, Base64.decode(iv, Base64.NO_WRAP)))
            String(doFinal(Base64.decode(ct, Base64.NO_WRAP)))
        }.takeIf { it.startsWith("qtk_") }
    } catch (e: Exception) { null }

    /** 存金鑰（null 是刪掉）；不是 qtk_ 開頭的不收，回 false */
    fun save(ctx: Context, key: String?): Boolean {
        val p = ctx.getSharedPreferences(prefs, Context.MODE_PRIVATE)
        if (key == null) { p.edit().clear().apply(); return true }
        if (!key.startsWith("qtk_")) return false
        val c = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, aes(true)) }
        val enc = { b: ByteArray -> Base64.encodeToString(b, Base64.NO_WRAP) }
        p.edit().putString("ct", enc(c.doFinal(key.toByteArray()))).putString("iv", enc(c.iv)).apply()
        return true
    }
}
