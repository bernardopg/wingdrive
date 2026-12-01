package com.wingdrive.core

import android.content.Context
import android.content.SharedPreferences

/** The background choice and what the service needs to start the core without the app. */
internal class BackgroundSyncPrefs(private val prefs: SharedPreferences) {
    fun isEnabled() = prefs.getBoolean(KEY_ENABLED, false)

    fun setEnabled(enabled: Boolean) {
        prefs.edit().putBoolean(KEY_ENABLED, enabled).apply()
    }

    fun dataDir(): String? = prefs.getString(KEY_DATA_DIR, null)

    fun deviceName(): String? = prefs.getString(KEY_DEVICE_NAME, null)

    fun rememberCoreArguments(dataDir: String, deviceName: String?) {
        prefs.edit()
            .putString(KEY_DATA_DIR, dataDir)
            .putString(KEY_DEVICE_NAME, deviceName)
            .apply()
    }

    companion object {
        private const val FILE = "wingdrive_background"
        private const val KEY_ENABLED = "enabled"
        private const val KEY_DATA_DIR = "data_dir"
        private const val KEY_DEVICE_NAME = "device_name"

        fun from(context: Context) = BackgroundSyncPrefs(
            context.applicationContext.getSharedPreferences(FILE, Context.MODE_PRIVATE),
        )
    }
}
