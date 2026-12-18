#include "file_drop.h"

#include <oleidl.h>
#include <shellapi.h>

#include <cmath>
#include <memory>
#include <string>

#include <flutter/standard_method_codec.h>

#include "utf8.h"

namespace {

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

class FileDrop::Target final : public IDropTarget {
 public:
  Target(FileDrop& owner, int64_t view, HWND window)
      : owner_(&owner), view_(view), window_(window) {}

  void Unregister() {
    owner_ = nullptr;
    RevokeDragDrop(window_);
    Release();
  }

  HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id, void** object) override;
  ULONG STDMETHODCALLTYPE AddRef() override;
  ULONG STDMETHODCALLTYPE Release() override;
  HRESULT STDMETHODCALLTYPE DragEnter(IDataObject* data, DWORD, POINTL point,
                                       DWORD* effect) override;
  HRESULT STDMETHODCALLTYPE DragOver(DWORD, POINTL point, DWORD* effect) override;
  HRESULT STDMETHODCALLTYPE DragLeave() override;
  HRESULT STDMETHODCALLTYPE Drop(IDataObject* data, DWORD, POINTL point,
                                  DWORD* effect) override;

 private:
  int64_t Match(POINTL point) const;

  FileDrop* owner_;
  const int64_t view_;
  const HWND window_;
  ULONG references_ = 1;
  std::wstring path_;
  DWORD attributes_ = INVALID_FILE_ATTRIBUTES;
};

FileDrop::FileDrop(flutter::BinaryMessenger* messenger)
    : channel_(messenger, "app.ekdys/file-drop",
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
        values->front().TryGetLongValue().value_or(0) <= 0) {
      result->Error("file_drop_region_invalid");
      return;
    }
    UpdateRegion(values->front().LongValue(), *values);
    result->Success();
  });
}

void FileDrop::UpdateRegion(int64_t id, const flutter::EncodableList& values) {
  if (values.size() == 7) {
    const auto* name = std::get_if<std::string>(&values[1]);
    const auto kind = name ? file_drop::ParseKind(*name) : file_drop::Kind::invalid;
    const auto view = values[2].TryGetLongValue();
    const auto* x = std::get_if<double>(&values[3]);
    const auto* y = std::get_if<double>(&values[4]);
    const auto* width = std::get_if<double>(&values[5]);
    const auto* height = std::get_if<double>(&values[6]);
    if (view && targets_.contains(*view) && kind != file_drop::Kind::invalid &&
        x && y && width && height && *x >= 0 && *y >= 0 && *width > 0 && *height > 0 &&
        std::isfinite(*x + *width) && std::isfinite(*y + *height)) {
      regions_[id] = {*view, kind, *x, *y, *width, *height};
      return;
    }
  }
  regions_.erase(id);
  if (highlighted_ == id) Highlight(0);
}

FileDrop::~FileDrop() {
  channel_.SetMethodCallHandler(nullptr);
  for (const auto& entry : targets_) entry.second->Unregister();
}

void FileDrop::Attach(int64_t view, HWND window) {
  auto* target = new Target(*this, view, window);
  if (SUCCEEDED(RegisterDragDrop(window, target))) {
    targets_.emplace(view, target);
  } else {
    target->Release();
  }
}

void FileDrop::Detach(int64_t view) {
  const auto it = targets_.find(view);
  if (it == targets_.end()) return;
  it->second->Unregister();
  targets_.erase(it);
  std::erase_if(regions_, [view](const auto& entry) { return entry.second.view == view; });
  if (highlighted_ && !regions_.contains(highlighted_)) Highlight(0);
}

HRESULT STDMETHODCALLTYPE FileDrop::Target::QueryInterface(REFIID id, void** object) {
  if (!object) return E_POINTER;
  *object = nullptr;
  if (id != IID_IUnknown && id != IID_IDropTarget) return E_NOINTERFACE;
  *object = static_cast<IDropTarget*>(this);
  AddRef();
  return S_OK;
}

ULONG STDMETHODCALLTYPE FileDrop::Target::AddRef() { return ++references_; }

ULONG STDMETHODCALLTYPE FileDrop::Target::Release() {
  const ULONG count = --references_;
  if (count == 0) delete this;
  return count;
}

void FileDrop::Highlight(int64_t id) {
  if (highlighted_ == id) return;
  highlighted_ = id;
  flutter::EncodableList ids;
  if (id) ids.emplace_back(id);
  channel_.InvokeMethod("highlights",
                        std::make_unique<flutter::EncodableValue>(ids));
}

int64_t FileDrop::Target::Match(POINTL point) const {
  if (!owner_ || !IsWindowVisible(window_) || !IsWindowEnabled(GetAncestor(window_, GA_ROOT)) ||
      path_.empty() ||
      attributes_ == INVALID_FILE_ATTRIBUTES ||
      (attributes_ & FILE_ATTRIBUTE_REPARSE_POINT)) return 0;
  POINT client{point.x, point.y};
  if (!ScreenToClient(window_, &client)) return 0;
  const UINT dpi = GetDpiForWindow(window_);
  if (!dpi) return 0;
  const double x = static_cast<double>(client.x) * USER_DEFAULT_SCREEN_DPI / dpi;
  const double y = static_cast<double>(client.y) * USER_DEFAULT_SCREEN_DPI / dpi;
  const bool directory = (attributes_ & FILE_ATTRIBUTE_DIRECTORY) != 0;
  for (auto entry = owner_->regions_.rbegin(); entry != owner_->regions_.rend(); ++entry) {
    const auto& region = entry->second;
    if (region.view != view_ || x < region.x || x >= region.x + region.width ||
        y < region.y || y >= region.y + region.height) continue;
    if (file_drop::Accepts(region.kind, path_, directory, L'\\')) {
      return entry->first;
    }
  }
  return 0;
}

HRESULT STDMETHODCALLTYPE FileDrop::Target::DragEnter(IDataObject* data, DWORD keys,
                                             POINTL point, DWORD* effect) {
  path_ = LocalPath(data);
  attributes_ = path_.empty() ? INVALID_FILE_ATTRIBUTES : GetFileAttributesW(path_.c_str());
  return DragOver(keys, point, effect);
}

HRESULT STDMETHODCALLTYPE FileDrop::Target::DragOver(DWORD, POINTL point, DWORD* effect) {
  if (!effect) return E_POINTER;
  const int64_t id = (*effect & DROPEFFECT_COPY) ? Match(point) : 0;
  if (owner_) owner_->Highlight(id);
  *effect = id ? DROPEFFECT_COPY : DROPEFFECT_NONE;
  return S_OK;
}

HRESULT STDMETHODCALLTYPE FileDrop::Target::DragLeave() {
  if (owner_) owner_->Highlight(0);
  path_.clear();
  attributes_ = INVALID_FILE_ATTRIBUTES;
  return S_OK;
}

HRESULT STDMETHODCALLTYPE FileDrop::Target::Drop(IDataObject* data, DWORD, POINTL point,
                                        DWORD* effect) {
  if (!effect) return E_POINTER;
  const bool same_path = owner_ && !path_.empty() && LocalPath(data) == path_;
  if (same_path) attributes_ = GetFileAttributesW(path_.c_str());
  const int64_t id = same_path && (*effect & DROPEFFECT_COPY) ? Match(point) : 0;
  const auto path = id ? Utf8FromUtf16(path_.c_str()) : std::string{};
  const bool directory = (attributes_ & FILE_ATTRIBUTE_DIRECTORY) != 0;
  DragLeave();
  *effect = path.empty() ? DROPEFFECT_NONE : DROPEFFECT_COPY;
  if (owner_ && !path.empty()) {
    using flutter::EncodableValue;
    owner_->channel_.InvokeMethod("drop", std::make_unique<EncodableValue>(
        flutter::EncodableMap{
            {EncodableValue("id"), EncodableValue(id)},
            {EncodableValue("path"), EncodableValue(path)},
            {EncodableValue("directory"), EncodableValue(directory)},
        }));
  }
  return S_OK;
}
