package dev.agentdock.mobile;

import com.getcapacitor.JSObject;
import com.getcapacitor.Plugin;
import com.getcapacitor.PluginCall;
import com.getcapacitor.PluginMethod;
import com.getcapacitor.annotation.CapacitorPlugin;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.SocketTimeoutException;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.Iterator;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLSocketFactory;
import javax.net.ssl.TrustManager;
import javax.net.ssl.X509TrustManager;

/**
 * HTTPS to the AgentDock computer with certificate pinning (desktop/docs/REMOTE_API.md §1).
 *
 * The computer uses a self-signed certificate; the phone gets the SHA-256 of its DER from the
 * pairing QR. A connection is accepted only when the server's leaf certificate hashes to exactly
 * that value. Public CAs are not consulted and the host name is not checked (the computer is
 * reached by LAN / private-network IP), as the API specifies. Everything else fails closed.
 *
 * Error codes for JS: CERT_MISMATCH, TIMEOUT, NETWORK, BAD_REQUEST.
 */
@CapacitorPlugin(name = "PinnedHttp")
public class PinnedHttpPlugin extends Plugin {
    private static final int MAX_RESPONSE = 8 * 1024 * 1024;
    private static final int CONNECT_TIMEOUT_MS = 10_000;

    // Own threads: Capacitor runs plugin methods on one shared thread, and the 25 s long poll
    // must not block other requests or the secure store.
    private final ExecutorService pool = Executors.newCachedThreadPool();
    // One SSLContext per fingerprint so HttpURLConnection can reuse kept-alive connections.
    private final Map<String, SSLSocketFactory> factories = new ConcurrentHashMap<>();

    static final class PinMismatch extends CertificateException {
        PinMismatch() { super("certificate fingerprint mismatch"); }
    }

    static String sha256Hex(byte[] data) throws Exception {
        byte[] d = MessageDigest.getInstance("SHA-256").digest(data);
        StringBuilder sb = new StringBuilder(d.length * 2);
        for (byte b : d) sb.append(String.format("%02x", b));
        return sb.toString();
    }

    static final class PinningTrustManager implements X509TrustManager {
        private final byte[] expected;
        PinningTrustManager(String fingerprintHex) {
            expected = fingerprintHex.getBytes(StandardCharsets.US_ASCII);
        }
        @Override public void checkClientTrusted(X509Certificate[] chain, String authType) throws CertificateException {
            throw new CertificateException("client certificates are not used");
        }
        @Override public void checkServerTrusted(X509Certificate[] chain, String authType) throws CertificateException {
            if (chain == null || chain.length == 0) throw new PinMismatch();
            String actual;
            try {
                actual = sha256Hex(chain[0].getEncoded());
            } catch (Exception e) {
                throw new PinMismatch();
            }
            if (!MessageDigest.isEqual(expected, actual.getBytes(StandardCharsets.US_ASCII))) throw new PinMismatch();
        }
        @Override public X509Certificate[] getAcceptedIssuers() { return new X509Certificate[0]; }
    }

    private SSLSocketFactory factoryFor(String fp) throws Exception {
        SSLSocketFactory f = factories.get(fp);
        if (f != null) return f;
        SSLContext ctx = SSLContext.getInstance("TLS");
        ctx.init(null, new TrustManager[] { new PinningTrustManager(fp) }, null);
        f = ctx.getSocketFactory();
        factories.put(fp, f);
        return f;
    }

    private static boolean causedByPin(Throwable t) {
        for (int i = 0; t != null && i < 10; i++, t = t.getCause()) if (t instanceof PinMismatch) return true;
        return false;
    }

    private static byte[] readAll(InputStream in) throws IOException {
        if (in == null) return new byte[0];
        try (InputStream s = in) {
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            byte[] buf = new byte[16 * 1024];
            int n;
            while ((n = s.read(buf)) != -1) {
                if (out.size() + n > MAX_RESPONSE) throw new IOException("response too large");
                out.write(buf, 0, n);
            }
            return out.toByteArray();
        }
    }

    @PluginMethod
    public void request(PluginCall call) {
        final String url = call.getString("url");
        final String method = call.getString("method", "GET");
        final String fp = call.getString("fingerprint");
        final String body = call.getString("body");
        final JSObject headers = call.getObject("headers", new JSObject());
        final int timeoutMs = Math.max(1000, Math.min(call.getInt("timeoutMs", 30_000), 120_000));

        if (url == null || !url.startsWith("https://")) { call.reject("https URL required", "BAD_REQUEST"); return; }
        if (fp == null || !fp.matches("[0-9a-f]{64}")) { call.reject("fingerprint required", "BAD_REQUEST"); return; }
        if (!"GET".equals(method) && !"POST".equals(method)) { call.reject("unsupported method", "BAD_REQUEST"); return; }

        pool.execute(() -> {
            HttpsURLConnection c = null;
            try {
                c = (HttpsURLConnection) new URL(url).openConnection();
                c.setSSLSocketFactory(factoryFor(fp));
                // The pinned certificate is the identity; host names are LAN / private IPs.
                c.setHostnameVerifier((host, session) -> true);
                c.setInstanceFollowRedirects(false);
                c.setUseCaches(false);
                c.setConnectTimeout(Math.min(CONNECT_TIMEOUT_MS, timeoutMs));
                c.setReadTimeout(timeoutMs);
                c.setRequestMethod(method);
                Iterator<String> keys = headers.keys();
                while (keys.hasNext()) {
                    String k = keys.next();
                    String v = headers.optString(k, null);
                    if (v != null) c.setRequestProperty(k, v);
                }
                if (body != null && "POST".equals(method)) {
                    byte[] b = body.getBytes(StandardCharsets.UTF_8);
                    c.setDoOutput(true);
                    c.setFixedLengthStreamingMode(b.length);
                    try (OutputStream os = c.getOutputStream()) { os.write(b); }
                }
                int status = c.getResponseCode();
                byte[] data = readAll(status >= 400 ? c.getErrorStream() : c.getInputStream());

                JSObject h = new JSObject();
                for (Map.Entry<String, List<String>> e : c.getHeaderFields().entrySet()) {
                    if (e.getKey() == null || e.getValue() == null) continue;
                    h.put(e.getKey().toLowerCase(), String.join(", ", e.getValue()));
                }
                JSObject res = new JSObject();
                res.put("status", status);
                res.put("headers", h);
                res.put("body", new String(data, StandardCharsets.UTF_8));
                call.resolve(res);
            } catch (Exception e) {
                // Never include headers or bodies (they may hold the token) in errors.
                if (causedByPin(e)) call.reject("certificate fingerprint mismatch", "CERT_MISMATCH");
                else if (e instanceof SocketTimeoutException) call.reject("timeout", "TIMEOUT");
                else call.reject("network error", "NETWORK");
            } finally {
                if (c != null) c.disconnect();
            }
        });
    }

    @Override
    protected void handleOnDestroy() {
        pool.shutdownNow();
    }
}
