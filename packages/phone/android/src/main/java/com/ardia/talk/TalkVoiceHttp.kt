package com.ardia.talk

import java.io.ByteArrayInputStream
import java.io.FilterInputStream
import java.net.HttpURLConnection
import java.net.URL

object TalkVoiceHttp : TalkVoiceDownload.Transport {
    private const val TIMEOUT_MILLIS = 30_000

    override fun get(url: String): TalkVoiceDownload.Response {
        val connection = URL(url).openConnection() as HttpURLConnection
        connection.instanceFollowRedirects = false
        connection.connectTimeout = TIMEOUT_MILLIS
        connection.readTimeout = TIMEOUT_MILLIS
        connection.useCaches = false
        connection.setRequestProperty("Accept-Encoding", "identity")
        connection.setRequestProperty("User-Agent", "Ardia")
        try {
            val status = connection.responseCode
            val stream = if (status in 200..299) connection.inputStream else connection.errorStream ?: ByteArrayInputStream(ByteArray(0))
            val body = object : FilterInputStream(stream) {
                override fun close() {
                    runCatching { super.close() }
                    connection.disconnect()
                }
            }
            return TalkVoiceDownload.Response(status, connection.getHeaderField("Location"), connection.contentLengthLong.takeIf { it >= 0 }, body)
        } catch (failure: Exception) {
            connection.disconnect()
            throw failure
        }
    }
}
