#ifndef RUNNER_FILE_DROP_H_
#define RUNNER_FILE_DROP_H_

#include <windows.h>
#include <flutter/encodable_value.h>
#include <flutter/method_channel.h>

#include <cstdint>
#include <map>

#include "../../desktop/file_drop_types.h"

// One channel per engine, one OLE registration per attached Flutter view.
class FileDrop {
 public:
  explicit FileDrop(flutter::BinaryMessenger* messenger);
  ~FileDrop();
  void Attach(int64_t view, HWND window);
  void Detach(int64_t view);

 private:
  class Target;
  struct Region {
    int64_t view;
    file_drop::Kind kind;
    double x, y, width, height;
  };

  void Highlight(int64_t id);
  void UpdateRegion(int64_t id, const flutter::EncodableList& values);

  flutter::MethodChannel<flutter::EncodableValue> channel_;
  std::map<int64_t, Target*> targets_;
  std::map<int64_t, Region> regions_;
  int64_t highlighted_ = 0;
};

#endif  // RUNNER_FILE_DROP_H_
