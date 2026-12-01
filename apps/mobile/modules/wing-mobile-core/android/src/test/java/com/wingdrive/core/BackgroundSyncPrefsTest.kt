package com.wingdrive.core

import android.content.SharedPreferences
import java.lang.reflect.Proxy
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BackgroundSyncPrefsTest {
    @Test
    fun readsDefaultsAndPersistsTheServiceChoiceAcrossInstances() {
        val storage = MemoryPreferences().storage
        val settings = BackgroundSyncPrefs(storage)
        assertFalse(settings.isEnabled())
        assertNull(settings.dataDir())
        assertNull(settings.deviceName())

        settings.setEnabled(true)
        val service = BackgroundSyncPrefs(storage)
        assertTrue(service.isEnabled())
        assertNull(service.dataDir())
        service.setEnabled(false)
        assertFalse(settings.isEnabled())
    }

    @Test
    fun storesCoreArgumentsTogetherAndClearsAnOldDeviceName() {
        val memory = MemoryPreferences()
        val settings = BackgroundSyncPrefs(memory.storage)
        settings.setEnabled(true)
        settings.rememberCoreArguments("/files/core", "Test phone")

        val service = BackgroundSyncPrefs(memory.storage)
        assertEquals("/files/core", service.dataDir())
        assertEquals("Test phone", service.deviceName())
        assertEquals(listOf(setOf("enabled"), setOf("data_dir", "device_name")), memory.batches)

        service.rememberCoreArguments("/files/moved", null)
        assertEquals("/files/moved", settings.dataDir())
        assertNull(settings.deviceName())
        assertTrue(settings.isEnabled())
    }

    private class MemoryPreferences {
        private val values = mutableMapOf<String, Any?>()
        val batches = mutableListOf<Set<String>>()
        val storage = proxy(SharedPreferences::class.java) { method, args ->
            when (method) {
                "getString", "getBoolean" -> values[args[0]] ?: args[1]
                "edit" -> editor()
                else -> error("Unexpected SharedPreferences method: $method")
            }
        }

        private fun editor(): SharedPreferences.Editor {
            val pending = mutableMapOf<String, Any?>()
            lateinit var editor: SharedPreferences.Editor
            editor = proxy(SharedPreferences.Editor::class.java) { method, args ->
                when (method) {
                    "putString", "putBoolean" -> {
                        pending[args[0] as String] = args[1]
                        editor
                    }
                    "apply" -> {
                        batches.add(pending.keys.toSet())
                        values.putAll(pending)
                        null
                    }
                    else -> error("Unexpected SharedPreferences.Editor method: $method")
                }
            }
            return editor
        }

        private fun <T> proxy(type: Class<T>, call: (String, Array<out Any?>) -> Any?): T = type.cast(
            Proxy.newProxyInstance(type.classLoader, arrayOf(type)) { _, method, args ->
                call(method.name, args ?: emptyArray())
            },
        )!!
    }
}
