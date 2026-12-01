package com.wingdrive.core

import expo.modules.kotlin.Promise
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class WingCorePromiseTest {
    @Test
    fun resolvesWithTheUnmodifiedRpcEnvelope() {
        val promise = RecordingPromise()
        val response = """{"jsonrpc":"2.0","id":"mobile-42","result":null}"""

        WingCorePromise(promise).resolve(response)

        assertEquals(listOf(response), promise.resolutions)
        assertTrue(promise.rejections.isEmpty())
    }

    @Test
    fun rejectsWithTheBridgeErrorCodeAndOriginalMessage() {
        val promise = RecordingPromise()

        WingCorePromise(promise).reject("Core not initialized")

        assertEquals(listOf(Triple("CORE_ERROR", "Core not initialized", null)), promise.rejections)
        assertTrue(promise.resolutions.isEmpty())
    }

    private class RecordingPromise : Promise {
        val resolutions = mutableListOf<Any?>()
        val rejections = mutableListOf<Triple<String?, String?, Throwable?>>()

        override fun resolve(value: Any?) {
            resolutions.add(value)
        }

        override fun reject(code: String?, message: String?, cause: Throwable?) {
            rejections.add(Triple(code, message, cause))
        }
    }
}
