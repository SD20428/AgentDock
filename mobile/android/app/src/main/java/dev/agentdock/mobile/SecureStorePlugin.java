package dev.agentdock.mobile;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;

import com.getcapacitor.JSObject;
import com.getcapacitor.Plugin;
import com.getcapacitor.PluginCall;
import com.getcapacitor.PluginMethod;
import com.getcapacitor.annotation.CapacitorPlugin;

import java.nio.charset.StandardCharsets;
import java.security.KeyStore;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Device tokens encrypted with a non-exportable AES-256-GCM key in the Android Keystore
 * (hardware-backed where the phone has it). Only ciphertext is written to app-private
 * SharedPreferences, which are excluded from backup / device transfer. Values never reach logs.
 */
@CapacitorPlugin(name = "SecureStore")
public class SecureStorePlugin extends Plugin {
    private static final String ALIAS = "agentdock_device_tokens";
    private static final String PREFS = "agentdock_secure";

    private synchronized SecretKey key() throws Exception {
        KeyStore ks = KeyStore.getInstance("AndroidKeyStore");
        ks.load(null);
        if (ks.containsAlias(ALIAS)) return ((KeyStore.SecretKeyEntry) ks.getEntry(ALIAS, null)).getSecretKey();
        KeyGenerator g = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        g.init(new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return g.generateKey();
    }

    private SharedPreferences prefs() {
        return getContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    @PluginMethod
    public void set(PluginCall call) {
        String k = call.getString("key");
        String v = call.getString("value");
        if (k == null || v == null) { call.reject("key and value required"); return; }
        try {
            Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
            c.init(Cipher.ENCRYPT_MODE, key());
            c.updateAAD(k.getBytes(StandardCharsets.UTF_8)); // ciphertext bound to its entry
            byte[] ct = c.doFinal(v.getBytes(StandardCharsets.UTF_8));
            String rec = Base64.encodeToString(c.getIV(), Base64.NO_WRAP) + ":" + Base64.encodeToString(ct, Base64.NO_WRAP);
            if (!prefs().edit().putString(k, rec).commit()) throw new IllegalStateException("write failed");
            call.resolve();
        } catch (Exception e) {
            call.reject("secure store write failed");
        }
    }

    @PluginMethod
    public void get(PluginCall call) {
        String k = call.getString("key");
        JSObject res = new JSObject();
        res.put("value", null);
        if (k == null) { call.resolve(res); return; }
        String rec = prefs().getString(k, null);
        if (rec == null) { call.resolve(res); return; }
        try {
            String[] parts = rec.split(":", 2);
            Cipher c = Cipher.getInstance("AES/GCM/NoPadding");
            c.init(Cipher.DECRYPT_MODE, key(), new GCMParameterSpec(128, Base64.decode(parts[0], Base64.NO_WRAP)));
            c.updateAAD(k.getBytes(StandardCharsets.UTF_8));
            res.put("value", new String(c.doFinal(Base64.decode(parts[1], Base64.NO_WRAP)), StandardCharsets.UTF_8));
        } catch (Exception e) {
            // Key lost (e.g. data restored onto another phone) or corrupted → not registered.
            prefs().edit().remove(k).apply();
        }
        call.resolve(res);
    }

    @PluginMethod
    public void remove(PluginCall call) {
        String k = call.getString("key");
        if (k != null) prefs().edit().remove(k).commit();
        call.resolve();
    }
}
