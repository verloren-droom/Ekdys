package dev.ekdys.clipboard.test;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.os.Bundle;
import android.widget.TextView;
import dev.ekdys.cli.ClipboardAdapter;
import org.json.JSONObject;
import java.nio.charset.StandardCharsets;
import java.io.FileOutputStream;

/** Synthetic native-adapter probe only; not the product GUI or a login entry. */
public final class ClipboardActivity extends Activity {
    private boolean started;
    private int checks;
    private String failure;
    private boolean paused;
    @Override public void onCreate(Bundle bundle) {
        super.onCreate(bundle);
        TextView view = new TextView(this);
        view.setText("Ekdys synthetic clipboard adapter checks");
        setContentView(view);
    }
    private JSONObject exchange(boolean resumed, String request) throws Exception {
        return new JSONObject(new String(ClipboardAdapter.exchange(this, resumed,
            request.getBytes(StandardCharsets.UTF_8)), StandardCharsets.UTF_8));
    }
    private void check(boolean value) {
        if (!value) throw new AssertionError("clipboard check " + checks);
        checks++;
    }
    private String read(int bound) {
        return "{\"clipboardVersion\":1,\"operation\":\"read\",\"maxBytes\":" + bound + "}";
    }
    private String write(String text) throws Exception {
        return new JSONObject().put("clipboardVersion", 1).put("operation", "write").put("text", text).toString();
    }
    @Override public void onWindowFocusChanged(boolean focus) {
        super.onWindowFocusChanged(focus);
        if (!focus || started) return;
        started = true;
        try {
            check(exchange(true, write("synthetic\n文字🙂")).getString("operation").equals("write"));
            check(exchange(true, read(8192)).getString("text").equals("synthetic\n文字🙂"));
            ClipboardManager unchanged = getSystemService(ClipboardManager.class);
            for (String invalid : new String[] {
                "{\"clipboardVersion\":1,\"operation\":\"write\",\"text\":\"a\",\"text\":\"b\"}",
                "{\"clipboardVersion\":1,\"operation\":\"write\",\"text\":\"a\",\"te\\u0078t\":\"b\"}",
                "{\"clipboardVersion\":1,\"operation\":\"read\",\"maxBytes\":1,\"maxBytes\":8192}",
                "{clipboardVersion:1,operation:'write',text:'b'}",
                "{\"clipboardVersion\":1,/* comment */\"operation\":\"write\",\"text\":\"b\"}",
                "{\"clipboardVersion\":1,\"operation\":\"read\",\"maxBytes\":\"8192\"}",
                "{\"clipboardVersion\":1,\"operation\":\"read\",\"maxBytes\":8192} trailing",
                "\ufeff{\"clipboardVersion\":1,\"operation\":\"write\",\"text\":\"b\"}",
                "{\"clipboardVersion\":1,\"operation\":\"write\",\"text\":\"a\\q\"}",
                "{\"clipboardVersion\":1,\"operation\":\"write\",\"text\":\"a\nb\"}",
            }) {
                ClipData before = unchanged.getPrimaryClip();
                check(exchange(true, invalid).getString("code").equals("clipboard_request_invalid"));
                check(unchanged.getPrimaryClip().getItemAt(0).getText().toString()
                        .equals(before.getItemAt(0).getText().toString()));
            }
            byte[] invalidUtf8 = new byte[] {(byte) 0xff};
            check(new JSONObject(new String(ClipboardAdapter.exchange(this, true, invalidUtf8),
                    StandardCharsets.UTF_8)).getString("code").equals("clipboard_request_invalid"));
            check(invalidUtf8[0] == 0);
            check(exchange(true, read(1)).getString("code").equals("clipboard_too_large"));
            check(exchange(false, read(8192)).getString("code").equals("clipboard_denied"));
            check(exchange(true, write(new String(new char[8193]).replace('\0', 'x'))).getString("code").equals("clipboard_too_large"));
            check(exchange(true, write("")).getString("operation").equals("write"));
            check(exchange(true, read(8192)).getString("text").equals(""));
            ClipboardManager manager = getSystemService(ClipboardManager.class);
            ClipData multiple = ClipData.newPlainText("synthetic", "a");
            multiple.addItem(new ClipData.Item("b"));
            manager.setPrimaryClip(multiple);
            check(exchange(true, read(8192)).getString("code").equals("clipboard_empty_type"));
            ClipData html = ClipData.newHtmlText("synthetic", "a", "<b>a</b>");
            manager.setPrimaryClip(html);
            check(exchange(true, read(8192)).getString("code").equals("clipboard_empty_type"));
            check(exchange(true, write("Ekdys synthetic test completed")).getString("operation").equals("write"));
            check(exchange(true, read(8192)).getString("text").equals("Ekdys synthetic test completed"));
        } catch (Throwable error) { failure = error.getClass().getSimpleName() + ":check:" + checks; }
        finish();
    }
    @Override public void onPause() {
        super.onPause();
        if (!started || paused) return;
        paused = true;
        try {
            check(exchange(false, read(8192)).getString("code").equals("clipboard_denied"));
            JSONObject result = new JSONObject().put("checks", checks).put("passed", failure == null)
                .put("failure", failure == null ? JSONObject.NULL : failure);
            try (FileOutputStream file = openFileOutput("result.json", MODE_PRIVATE)) {
                file.write(result.toString().getBytes(StandardCharsets.UTF_8));
            }
        } catch (Throwable ignored) { /* missing result is a failed probe */ }
    }
}
