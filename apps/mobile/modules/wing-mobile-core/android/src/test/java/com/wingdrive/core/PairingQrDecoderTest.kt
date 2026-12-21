package com.wingdrive.core

import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.nio.ByteBuffer

class PairingQrDecoderTest {
    @Test
    fun readsPaddedFramesWithAnUnpaddedFinalRowAndPreservesTheBuffer() {
        val payload = """{"version":2,"words":"abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about","node_id":null}"""
        val width = 320
        val stride = 336
        val qr = QRCodeWriter().encode(payload, BarcodeFormat.QR_CODE, width, width)
        val frame = ByteBuffer.allocateDirect(3 + (width - 1) * stride + width)
        frame.position(3)
        val decoder = PairingQrDecoder()
        assertNull(decoder.decode(frame, width, width, stride))
        for (y in 0 until width) {
            for (x in 0 until width) {
                frame.put(3 + y * stride + x, if (qr[y, x]) 0 else -1)
            }
        }
        assertEquals(payload, decoder.decode(frame, width, width, stride))
        assertEquals(3, frame.position())
        frame.limit(frame.limit() - 1)
        assertNull(decoder.decode(frame, width, width, stride))
    }
}
