#pragma once

#include <flutter_windows.h>
#include <winrt/Windows.Media.Playback.h>

#include <memory>

// Frame-server output stays on the same graphics adapter as Flutter.
class MediaTexture {
 public:
  MediaTexture(FlutterDesktopEngineRef engine,
               const winrt::Windows::Media::Playback::MediaPlayer& player);
  ~MediaTexture();
  int64_t id() const;
  bool ready() const;

 private:
  struct Frames;
  std::shared_ptr<Frames> frames_;
  winrt::Windows::Media::Playback::MediaPlayer::VideoFrameAvailable_revoker subscription_;
};
