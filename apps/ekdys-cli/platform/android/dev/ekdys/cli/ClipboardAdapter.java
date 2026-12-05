package dev.ekdys.cli;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.os.Looper;
import android.util.JsonReader;
import android.util.JsonToken;
import org.json.JSONException;
import org.json.JSONObject;
import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;

/** Trusted CLI platform code, not a WebView JavascriptInterface or exported
 * component. The Rust owner checks its original Host ticket before dispatch and
 * again before delivery. This class never approves a plugin or stores grants.
 * Call on the foreground UI thread after the trusted native bridge has bound
 * the current Activity. No Android runtime permission exists for plain text
 * clipboard; foreground/OS privacy rules still apply, independently of Host.
 */
public final class ClipboardAdapter {
    private ClipboardAdapter() {}

    public static byte[] exchange(Activity activity, boolean resumed, byte[] request) {
        try {
            if (Looper.myLooper() != Looper.getMainLooper() || activity == null
                    || !resumed || activity.isFinishing() || activity.isDestroyed()
                    || !activity.hasWindowFocus()) return failure("clipboard_denied");
            Request input;
            try { input = Request.parse(request); }
            catch (IOException | RuntimeException invalid) {
                return failure("clipboard_request_invalid");
            }
            String operation = input.operation;
            ClipboardManager clipboard = activity.getSystemService(ClipboardManager.class);
            if (clipboard == null) return failure("clipboard_unavailable");
            JSONObject result = new JSONObject().put("clipboardVersion", 1).put("operation", operation);
            if (operation.equals("read")) {
                ClipData clip = clipboard.getPrimaryClip();
                if (clip == null) {
                    // No clip and an OS privacy denial can both return null.
                    // Do not report absence as a successfully authorized read.
                    return failure("clipboard_unavailable");
                }
                if (clip.getItemCount() != 1 || !clip.getDescription().hasMimeType(ClipDescription.MIMETYPE_TEXT_PLAIN))
                    return failure("clipboard_empty_type");
                ClipData.Item item = clip.getItemAt(0);
                if (item.getUri() != null || item.getIntent() != null || item.getHtmlText() != null
                        || !(item.getText() instanceof String)) return failure("clipboard_empty_type");
                String text = (String) item.getText();
                if (!bounded(text, input.maxBytes)) return failure("clipboard_too_large");
                result.put("text", text);
            } else if (operation.equals("write")) {
                String text = input.text;
                if (!bounded(text, 8192)) return failure("clipboard_too_large");
                clipboard.setPrimaryClip(ClipData.newPlainText("Ekdys", text));
            } else return failure("clipboard_request_invalid");
            return result.toString().getBytes(StandardCharsets.UTF_8);
        } catch (SecurityException denied) { return failure("clipboard_denied"); }
        catch (RuntimeException | JSONException unavailable) { return failure("clipboard_unavailable"); }
        finally { if (request != null) Arrays.fill(request, (byte) 0); }
    }

    /** Fixed scalar schema, decoded once. The platform JSONObject parser is
     * permissive and overwrites duplicate names; never use it for requests.
     * No native service is obtained until this strict decoder has completed.
     */
    private static final class Request {
        String operation;
        String text;
        int maxBytes;

        static Request parse(byte[] bytes) throws IOException {
            if (bytes.length > 65536) throw new IOException();
            // JsonReader tolerates a leading BOM even in strict mode. Keep the
            // same UTF-8 object entry as Rust/macOS, before allocating text.
            int start = 0;
            while (start < bytes.length && (bytes[start] == 9 || bytes[start] == 10
                    || bytes[start] == 13 || bytes[start] == 32)) start++;
            if (start == bytes.length || bytes[start] != '{') throw new IOException();
            validateStrings(bytes, start);
            Request result = new Request();
            int seen = 0;
            try (JsonReader reader = new JsonReader(new InputStreamReader(
                    new ByteArrayInputStream(bytes), StandardCharsets.UTF_8.newDecoder()
                            .onMalformedInput(CodingErrorAction.REPORT)
                            .onUnmappableCharacter(CodingErrorAction.REPORT)))) {
                reader.setLenient(false);
                reader.beginObject();
                while (reader.hasNext()) {
                    String name = reader.nextName();
                    int field;
                    switch (name) {
                        case "clipboardVersion": field = 1; break;
                        case "operation": field = 2; break;
                        case "maxBytes": field = 4; break;
                        case "text": field = 8; break;
                        default: throw new IOException();
                    }
                    if ((seen & field) != 0) throw new IOException();
                    seen |= field;
                    if (field == 1) {
                        if (reader.peek() != JsonToken.NUMBER || reader.nextDouble() != 1.0)
                            throw new IOException();
                    } else if (field == 4) {
                        if (reader.peek() != JsonToken.NUMBER) throw new IOException();
                        double value = reader.nextDouble();
                        if (!(value >= 1 && value <= 8192) || value != Math.floor(value))
                            throw new IOException();
                        result.maxBytes = (int) value;
                    } else {
                        if (reader.peek() != JsonToken.STRING) throw new IOException();
                        if (field == 2) result.operation = reader.nextString();
                        else result.text = reader.nextString();
                    }
                }
                reader.endObject();
                if (reader.peek() != JsonToken.END_DOCUMENT) throw new IOException();
            }
            if (!(seen == 7 && "read".equals(result.operation))
                    && !(seen == 11 && "write".equals(result.operation))) throw new IOException();
            return result;
        }

        // Android JsonReader also tolerates invalid escapes and raw control
        // characters inside strings in non-lenient mode. Check only that lexical
        // gap without building another value tree or copying the request text;
        // the system decoder still owns UTF-8, object grammar and scalar values.
        private static void validateStrings(byte[] bytes, int start) throws IOException {
            boolean quoted = false;
            for (int i = start; i < bytes.length; i++) {
                int c = bytes[i] & 0xff;
                if (c == '"') { quoted = !quoted; continue; }
                if (!quoted) continue;
                if (c < 0x20) throw new IOException();
                if (c != '\\') continue;
                if (++i == bytes.length) throw new IOException();
                switch (bytes[i]) {
                    case '"': case '\\': case '/': case 'b': case 'f':
                    case 'n': case 'r': case 't': break;
                    case 'u':
                        int end = i + 4;
                        if (end >= bytes.length) throw new IOException();
                        while (i < end) {
                            int hex = bytes[++i] & 0xff;
                            if (!(hex >= '0' && hex <= '9') && !(hex >= 'a' && hex <= 'f')
                                    && !(hex >= 'A' && hex <= 'F')) throw new IOException();
                        }
                        break;
                    default: throw new IOException();
                }
            }
            if (quoted) throw new IOException();
        }
    }

    private static boolean bounded(String value, int max) {
        if (value.length() > max) return false;
        int bytes = 0;
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            if (Character.isHighSurrogate(c)) {
                if (++i >= value.length() || !Character.isLowSurrogate(value.charAt(i))) return false;
                bytes += 4;
            } else if (Character.isLowSurrogate(c)) return false;
            else bytes += c <= 0x7f ? 1 : c <= 0x7ff ? 2 : 3;
            if (bytes > max) return false;
        }
        return true;
    }

    private static byte[] failure(String code) {
        // Codes are fixed locally, never exception strings or clipboard text.
        return ("{\"clipboardVersion\":1,\"operation\":\"error\",\"code\":\"" + code + "\"}")
                .getBytes(StandardCharsets.UTF_8);
    }
}
