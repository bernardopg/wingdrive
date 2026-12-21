package com.wingdrive.core

import com.google.zxing.BinaryBitmap
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.nio.ByteBuffer

internal class PairingQrDecoder {
    private val reader = QRCodeReader()
    private var pixels = ByteArray(0)

    // CameraX YUV_420_888 has a one-byte Y pixel stride. The last row may omit padding.
    fun decode(buffer: ByteBuffer, width: Int, height: Int, stride: Int): String? {
        if (width <= 0 || height <= 0 || stride < width) return null
        val size = (height - 1L) * stride + width
        if (size > buffer.remaining()) return null
        if (pixels.size < size) pixels = ByteArray(size.toInt())
        buffer.duplicate().get(pixels, 0, size.toInt())
        val source = PlanarYUVLuminanceSource(pixels, stride, height, 0, 0, width, height, false)
        return try {
            reader.decode(BinaryBitmap(HybridBinarizer(source))).text
        } catch (_: ReaderException) {
            null
        }
    }
}
