#!/usr/bin/env python3
"""Offline stand-in for the standard CLI request command in the Flutter journey."""
import json
import os
from pathlib import Path
import signal
import struct
import sys


def read_frame():
    size, = struct.unpack(">I", sys.stdin.buffer.read(4))
    if not 0 < size <= 8192:
        raise ValueError("invalid test frame")
    data = sys.stdin.buffer.read(size)
    if len(data) != size:
        raise ValueError("truncated test frame")
    return data


def reply(value):
    data = json.dumps(value, ensure_ascii=False).encode("utf-8")
    sys.stdout.buffer.write(struct.pack(">I", len(data)) + data)
    sys.stdout.buffer.flush()


def response(body):
    reply({
        "status": "ok",
        "text": json.dumps({"body": body, "truncated": False}, ensure_ascii=False),
    })


assert sys.argv[1:] == ["request"]
request = json.loads(read_frame())
assert 0 < request["timeoutMs"] <= 45000
plan = json.loads(request["argument"])
mode = plan["mode"]
origin = "https://generativelanguage.googleapis.com"
models_path = "/v1beta/models"
binding = f"{models_path}/{{object}}:generateContent"
models = ["demo-chat", "provider-returned-model"]
preview = {
    "mode": mode,
    "scope": "google",
    "binding": binding,
    "authentication": "x-goog-api-key",
}
assert all(plan[key] == value for key, value in preview.items())

if mode in {"configure", "read"}:
    assert set(request) == {"argument", "timeoutMs"}
    assert plan["recipient"] == origin + models_path
    assert plan["label"] == "Google · Gemini"
    assert set(plan["response"]) == {
        "/models/*/name", "/models/*/inputTokenLimit",
        "/models/*/supportedGenerationMethods/*", "/nextPageToken",
    }
    assert "body" not in plan
    recipient = plan["recipient"]
    change_target = Path(__file__).with_name("change-read-target")
    if mode == "read" and change_target.is_file():
        reply({**preview, "recipient": recipient + "/other", "label": plan["label"]})
        if sys.stdin.buffer.read(1):
            Path(__file__).with_name("read-key-received").touch()
            raise AssertionError("changed read destination received the key")
        sys.exit(0)
    reply({
        **preview,
        "recipient": recipient,
        "label": plan["label"],
        **({"credentialCheck": True} if mode == "configure" else {}),
    })
    key = read_frame()
    assert key in {b"synthetic-key", b"synthetic-empty-catalog-key"}
    assert not sys.stdin.buffer.read(1)
    rows = []
    if key == b"synthetic-key":
        rows.append({
            "name": f"models/{models[0]}",
            "inputTokenLimit": 4080,
            "supportedGenerationMethods": ["generateContent"],
        })
        if mode == "read":
            rows.append({
                "name": f"models/{models[1]}",
                "supportedGenerationMethods": ["generateContent"],
            })
    rows.append({"name": "models/embedding", "supportedGenerationMethods": ["embedContent"]})
    response({"models": rows})
    sys.exit(0)

assert mode in {"select", "send"}
model = plan["label"]
assert model in models
assert plan["recipient"] == origin + binding.replace("{object}", model)
if mode == "select":
    assert set(request) == {"argument", "timeoutMs"}
    assert "body" not in plan and "response" not in plan
    reply({**preview, "recipient": plan["recipient"], "label": model, "excerpts": True})
    sys.exit(0)

assert model == models[0 if "布局？" in request["value"] else 1]
assert set(plan["response"]) == {
    "/candidates/0/finishReason", "/candidates/0/content/parts/*/text",
    "/candidates/0/content/parts/*/thought", "/usageMetadata/promptTokenCount",
}
assert plan["body"]["contents"] == [{"role": "user", "parts": [{"text": {"$input": True}}]}]
assert plan["body"]["generationConfig"] == {"maxOutputTokens": 512}
if request["value"] == "核对身份验证绑定":
    reply({
        **preview,
        "authentication": "bearer",
        "recipient": plan["recipient"],
        "label": model,
        "excerpts": True,
    })
    if sys.stdin.buffer.read(1):
        Path(__file__).with_name("binding-key-received").touch()
        raise AssertionError("changed authentication received the key")
    sys.exit(0)
reply({**preview, "recipient": plan["recipient"], "label": model, "excerpts": True})
assert read_frame() == b"synthetic-key"
assert (request.get("excerpt") is True) == ("640" in request["value"])
fields = {"argument", "value", "timeoutMs"}
if request.get("excerpt"):
    fields.add("excerpt")
assert set(request) == fields
if request.get("excerpt"):
    assert struct.unpack(">I", sys.stdin.buffer.read(4))[0] == 3
    assert read_frame() == b"const gap = 8;"
assert not sys.stdin.buffer.read(1)
if request["value"] == "等待停止的测试问题":
    signal.alarm(15)
    Path(__file__).with_name("stop-ready").write_text(str(os.getpid()))
    signal.pause()
    raise AssertionError("the request subprocess should have been stopped")

replies = {
    "怎样让插件在宽屏和窄屏之间切换布局？": "按工作区的可用宽度切换布局。这样桌面窗口缩窄时，也能使用和手机相同的单栏视图。\n\n```dart\nfinal width = constraints.maxWidth;\nreturn width < 640\n    ? CompactView()\n    : SplitView();\n```\n\n把当前会话和输入草稿保存在布局组件之外，切换时就能接着编辑。",
    "把窄屏阈值改成 640，再把间距从 8 改成 12。": "这两处可以分别采用。\n\n```diff\n@@ -1 +1 @@\n-const compact = 600;\n+const compact = 640;\n@@ -4 +4 @@\n-const gap = 8;\n+const gap = 12;\n```",
}
response({
    "candidates": [{
        "finishReason": "STOP",
        "content": {"parts": [
            {"text": "Provider thought must stay out of the reply", "thought": True},
            {"text": replies[request["value"]]},
        ]},
    }],
    "usageMetadata": {"promptTokenCount": 1020 if model == models[0] else 2040},
})
