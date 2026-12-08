#include "file_drop.h"

#include <shellapi.h>

#include <cmath>
#include <memory>
#include <string_view>

#include <flutter/standard_method_codec.h>

#include "utils.h"

namespace {

bool HasSuffix(std::wstring_view path, std::wstring_view suffix) {
  if (path.size() < suffix.size()) return false;
  return CompareStringOrdinal(path.data() + path.size() - suffix.size(),
                              static_cast<int>(suffix.size()), suffix.data(),
                              static_cast<int>(suffix.size()), TRUE) == CSTR_EQUAL;
}

std::wstring LocalPath(IDataObject* data) {
  if (!data) return {};
  FORMATETC format{CF_HDROP, nullptr, DVASPECT_CONTENT, -1, TYMED_HGLOBAL};
  STGMEDIUM medium{};
  if (FAILED(data->GetData(&format, &medium))) return {};
  std::wstring path;
  if (medium.tymed == TYMED_HGLOBAL && medium.hGlobal) {
    const auto files = reinterpret_cast<HDROP>(medium.hGlobal);
    if (DragQueryFileW(files, 0xffffffff, nullptr, 0) == 1) {
      const UINT length = DragQueryFileW(files, 0, nullptr, 0);
      if (length >= 3 && length < 32768) {
        path.resize(length + 1);
        if (DragQueryFileW(files, 0, path.data(), length + 1) == length) {
          path.resize(length);
        } else {
          path.clear();
        }
      }
    }
  }
  ReleaseStgMedium(&medium);
  if (path.size() < 3 || path[1] != L':' || path[2] != L'\\' ||
      path.find(L':', 2) != std::wstring::npos) {
    return {};
  }
  const auto drive = GetDriveTypeW(path.substr(0, 3).c_str());
  if (drive != DRIVE_FIXED && drive != DRIVE_REMOVABLE && drive != DRIVE_CDROM) {
    return {};
  }
  return path;
}

}  // namespace

FileDrop::FileDrop(HWND window, flutter::BinaryMessenger* messenger)
    : window_(window),
      channel_(messenger, "app.ekdys/file-drop",
               &flutter::StandardMethodCodec::GetInstance()) {
  channel_.SetMethodCallHandler([this](const auto& call, auto result) {
    if (call.method_name() == "payload") {
      result->Success(flutter::EncodableValue("path"));
      return;
    }
    if (call.method_name() != "region") {
      result->NotImplemented();
      return;
    }
    const auto* values =
        call.arguments() ? std::get_if<flutter::EncodableList>(call.arguments()) : nullptr;
    if (!values || (values->size() != 1 && values->size() != 7) ||
        (!std::holds_alternative<int32_t>((*values)[0]) &&
         !std::holds_alternative<int64_t>((*values)[0]))) {
      result->Error("file_drop_region_invalid");
      return;
    }
    const int64_t id = (*values)[0].LongValue();
    if (values->size() == 1) {
      regions_.erase(id);
      if (highlighted_ == id) Highlight(0);
    } else {
      const auto* kind = std::get_if<std::string>(&(*values)[1]);
      const auto* x = std::get_if<double>(&(*values)[3]);
      const auto* y = std::get_if<double>(&(*values)[4]);
      const auto* width = std::get_if<double>(&(*values)[5]);
      const auto* height = std::get_if<double>(&(*values)[6]);
      const auto within_window = [](const double* value) {
        return value && std::isfinite(*value) && *value >= 0 && *value <= 32768;
      };
      if (id > 0 && kind &&
          (*kind == "plugin" || *kind == "theme" || *kind == "serverProfile") &&
          within_window(x) && within_window(y) && within_window(width) &&
          within_window(height) && *width > 0 && *height > 0 &&
          (regions_.size() < 64 || regions_.find(id) != regions_.end())) {
        regions_[id] = {*kind, *x, *y, *width, *height};
      }
    }
    result->Success();
  });
}

FileDrop* FileDrop::Register(HWND window, flutter::BinaryMessenger* messenger) {
  auto* target = new FileDrop(window, messenger);
  if (SUCCEEDED(RegisterDragDrop(window, target))) return target;
  target->channel_.SetMethodCallHandler(nullptr);
  target->Release();
  return nullptr;
}

void FileDrop::Unregister() {
  channel_.SetMethodCallHandler(nullptr);
  const HWND window = window_;
  window_ = nullptr;
  RevokeDragDrop(window);
  Release();
}

HRESULT STDMETHODCALLTYPE FileDrop::QueryInterface(REFIID id, void** object) {
  if (!object) return E_POINTER;
  *object = nullptr;
  if (id != IID_IUnknown && id != IID_IDropTarget) return E_NOINTERFACE;
  *object = static_cast<IDropTarget*>(this);
  AddRef();
  return S_OK;
}

ULONG STDMETHODCALLTYPE FileDrop::AddRef() { return ++references_; }

ULONG STDMETHODCALLTYPE FileDrop::Release() {
  const ULONG count = --references_;
  if (count == 0) delete this;
  return count;
}

void FileDrop::Highlight(int64_t id) {
  if (!window_ || highlighted_ == id) return;
  highlighted_ = id;
  flutter::EncodableList ids;
  if (id) ids.emplace_back(id);
  channel_.InvokeMethod("highlights",
                        std::make_unique<flutter::EncodableValue>(ids));
}

int64_t FileDrop::Match(POINTL point) const {
  if (!window_ || !IsWindowVisible(window_) || path_.empty() ||
      attributes_ == INVALID_FILE_ATTRIBUTES ||
      (attributes_ & FILE_ATTRIBUTE_REPARSE_POINT)) return 0;
  POINT client{point.x, point.y};
  if (!ScreenToClient(window_, &client)) return 0;
  const UINT dpi = GetDpiForWindow(window_);
  if (!dpi) return 0;
  const double x = static_cast<double>(client.x) * USER_DEFAULT_SCREEN_DPI / dpi;
  const double y = static_cast<double>(client.y) * USER_DEFAULT_SCREEN_DPI / dpi;
  const bool directory = (attributes_ & FILE_ATTRIBUTE_DIRECTORY) != 0;
  for (auto entry = regions_.rbegin(); entry != regions_.rend(); ++entry) {
    const auto& region = entry->second;
    if (x < region.x || x >= region.x + region.width ||
        y < region.y || y >= region.y + region.height) continue;
    if (region.kind == "plugin" &&
        (directory || HasSuffix(path_, L".tar.gz") || HasSuffix(path_, L".tgz"))) {
      return entry->first;
    }
    if (region.kind == "theme" && !directory &&
        (HasSuffix(path_, L"\\theme.json") || HasSuffix(path_, L".zip"))) {
      return entry->first;
    }
    if (region.kind == "serverProfile" && !directory &&
        HasSuffix(path_, L".json")) {
      return entry->first;
    }
  }
  return 0;
}

HRESULT STDMETHODCALLTYPE FileDrop::DragEnter(IDataObject* data, DWORD keys,
                                             POINTL point, DWORD* effect) {
  path_ = LocalPath(data);
  attributes_ = path_.empty() ? INVALID_FILE_ATTRIBUTES : GetFileAttributesW(path_.c_str());
  return DragOver(keys, point, effect);
}

HRESULT STDMETHODCALLTYPE FileDrop::DragOver(DWORD, POINTL point, DWORD* effect) {
  if (!effect) return E_POINTER;
  const int64_t id = (*effect & DROPEFFECT_COPY) ? Match(point) : 0;
  Highlight(id);
  *effect = id ? DROPEFFECT_COPY : DROPEFFECT_NONE;
  return S_OK;
}

HRESULT STDMETHODCALLTYPE FileDrop::DragLeave() {
  Highlight(0);
  path_.clear();
  attributes_ = INVALID_FILE_ATTRIBUTES;
  return S_OK;
}

HRESULT STDMETHODCALLTYPE FileDrop::Drop(IDataObject* data, DWORD, POINTL point,
                                        DWORD* effect) {
  if (!effect) return E_POINTER;
  const bool same_path = window_ && !path_.empty() && LocalPath(data) == path_;
  if (same_path) attributes_ = GetFileAttributesW(path_.c_str());
  const int64_t id = same_path && (*effect & DROPEFFECT_COPY) ? Match(point) : 0;
  const auto path = id ? Utf8FromUtf16(path_.c_str()) : std::string{};
  const bool directory = (attributes_ & FILE_ATTRIBUTE_DIRECTORY) != 0;
  DragLeave();
  *effect = path.empty() ? DROPEFFECT_NONE : DROPEFFECT_COPY;
  if (!path.empty()) {
    using flutter::EncodableValue;
    channel_.InvokeMethod("drop", std::make_unique<EncodableValue>(
        flutter::EncodableMap{
            {EncodableValue("id"), EncodableValue(id)},
            {EncodableValue("path"), EncodableValue(path)},
            {EncodableValue("directory"), EncodableValue(directory)},
        }));
  }
  return S_OK;
}
