#ifndef RUNNER_FILE_DROP_H_
#define RUNNER_FILE_DROP_H_

#include <windows.h>
#include <oleidl.h>

#include <flutter/method_channel.h>

#include <cstdint>
#include <map>
#include <string>

#include "../../desktop/file_drop_types.h"

class FileDrop final : public IDropTarget {
 public:
  static FileDrop* Register(HWND window, flutter::BinaryMessenger* messenger);
  void Unregister();

  HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id, void** object) override;
  ULONG STDMETHODCALLTYPE AddRef() override;
  ULONG STDMETHODCALLTYPE Release() override;
  HRESULT STDMETHODCALLTYPE DragEnter(IDataObject* data, DWORD keys, POINTL point,
                                     DWORD* effect) override;
  HRESULT STDMETHODCALLTYPE DragOver(DWORD keys, POINTL point, DWORD* effect) override;
  HRESULT STDMETHODCALLTYPE DragLeave() override;
  HRESULT STDMETHODCALLTYPE Drop(IDataObject* data, DWORD keys, POINTL point,
                                DWORD* effect) override;

 private:
  struct Region {
    file_drop::Kind kind;
    double x, y, width, height;
  };

  FileDrop(HWND window, flutter::BinaryMessenger* messenger);
  void Highlight(int64_t id);
  int64_t Match(POINTL point) const;

  HWND window_;
  ULONG references_ = 1;
  std::map<int64_t, Region> regions_;
  int64_t highlighted_ = 0;
  std::wstring path_;
  DWORD attributes_ = INVALID_FILE_ATTRIBUTES;
  flutter::MethodChannel<flutter::EncodableValue> channel_;
};

#endif  // RUNNER_FILE_DROP_H_
