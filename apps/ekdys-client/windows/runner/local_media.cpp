#include "local_media.h"

#include <flutter/standard_method_codec.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Media.h>
#include <winrt/Windows.Media.Core.h>
#include <winrt/Windows.Media.Playback.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <string>

#include "media_stream.h"
#include "media_texture.h"

namespace {
using namespace std::chrono;
using winrt::Windows::Media::Core::MediaSource;
using winrt::Windows::Media::Playback::MediaPlayer;
using Value = flutter::EncodableValue;
using Fields = flutter::EncodableMap;
constexpr char kChannel[] = "app.ekdys/media";

const Value& Field(const Fields& args, const char* name) {
  static const Value missing;
  const auto it = args.find(Value(name));
  return it == args.end() ? missing : it->second;
}

Value Status(const char* state) {
  return Value(Fields{{Value("status"), Value(state)}});
}

void ClosePlaybackObject(const auto& object) noexcept {
  try {
    if (object) object.Close();
  } catch (const winrt::hresult_error&) {
    // A failed component must not prevent its peers from being closed.
  }
}
}  // namespace

class LocalMedia::Player {
 public:
  Player(flutter::BinaryMessenger* messenger, int64_t id, int64_t length)
      : bytes_(std::make_shared<MediaSourceBytes>(messenger, id, length)),
        controls_(messenger, std::string(kChannel) + "/" + std::to_string(id),
                  &flutter::StandardMethodCodec::GetInstance()) {}

  ~Player() {
    controls_.SetMethodCallHandler(nullptr);
    bytes_->Close();
    texture_.reset();
    failed_token_.revoke();
    ClosePlaybackObject(player_);
    ClosePlaybackObject(source_);
  }

  int64_t Open(FlutterDesktopEngineRef engine, bool video) {
    player_.AutoPlay(false);
    player_.CommandManager().IsEnabled(false);
    failed_token_ = player_.MediaFailed(winrt::auto_revoke,
        [failed = failed_](const auto&, const auto& event) {
          const int32_t code = event.ExtendedErrorCode();
          *failed = code ? code : E_FAIL;
        });
    if (video) texture_ = std::make_unique<MediaTexture>(engine, player_);
    source_ = MediaSource::CreateFromStream(bytes_->Open(), video ? L"video/mp4" : L"audio/mp4");
    player_.Source(source_);
    return texture_ ? texture_->id() : 0;
  }

  Value Command(const std::string& method, const Value* arguments) {
    if (const auto code = failed_->load()) {
      return Value(Fields{{Value("status"), Value("failed")}, {Value("code"), Value(code)}});
    }
    const auto session = player_.PlaybackSession();
    const int64_t duration = duration_cast<milliseconds>(session.NaturalDuration()).count();
    if (duration <= 0 || (texture_ && !texture_->ready())) return Status("loading");
    int64_t position = std::clamp<int64_t>(
        duration_cast<milliseconds>(session.Position()).count(), 0, duration);
    if (method == "play") {
      if (position == duration) {
        session.Position(milliseconds(0));
        position = 0;
      }
      player_.Play();
      playing_ = true;
    } else if (method == "pause") {
      player_.Pause();
      playing_ = false;
    } else if (method == "seek" && arguments) {
      const auto target = arguments->TryGetLongValue();
      if (!target || *target < 0 || *target > duration) return Status("failed");
      session.Position(milliseconds(*target));
      position = *target;
    } else if (method != "state") {
      return Status("failed");
    }
    if (position == duration) playing_ = false;
    return Value(Fields{{Value("status"), Value("ready")},
                        {Value("duration"), Value(duration)},
                        {Value("position"), Value(position)},
                        {Value("playing"), Value(playing_)}});
  }

  flutter::MethodChannel<Value>& controls() { return controls_; }

 private:
  std::shared_ptr<MediaSourceBytes> bytes_;
  flutter::MethodChannel<Value> controls_;
  MediaPlayer player_;
  MediaSource source_{nullptr};
  std::unique_ptr<MediaTexture> texture_;
  std::shared_ptr<std::atomic<int32_t>> failed_ = std::make_shared<std::atomic<int32_t>>(0);
  MediaPlayer::MediaFailed_revoker failed_token_;
  bool playing_ = false;
};

LocalMedia::LocalMedia(FlutterDesktopEngineRef engine, flutter::BinaryMessenger* messenger)
    : channel_(messenger, kChannel, &flutter::StandardMethodCodec::GetInstance()) {
  channel_.SetMethodCallHandler([this, engine, messenger](const auto& call, auto result) {
    if (call.method_name() != "create") {
      result->NotImplemented();
      return;
    }
    const auto* args = call.arguments() ? std::get_if<Fields>(call.arguments()) : nullptr;
    const int64_t id = args ? Field(*args, "id").TryGetLongValue().value_or(0) : 0;
    const int64_t size = args ? Field(*args, "size").TryGetLongValue().value_or(0) : 0;
    const auto* video = args ? std::get_if<bool>(&Field(*args, "video")) : nullptr;
    const auto* audio = args ? std::get_if<bool>(&Field(*args, "audio")) : nullptr;
    if (id <= 0 || size <= 0 || !audio || !video || (!*audio && !*video) || players_.contains(id)) {
      result->Error("media_invalid");
      return;
    }
    try {
      auto player = std::make_unique<Player>(messenger, id, size);
      const auto texture = player->Open(engine, *video);
      player->controls().SetMethodCallHandler([this, id](const auto& request, auto reply) {
        if (request.method_name() == "dispose") {
          // Destruction unregisters this handler, including its captures.
          const auto key = id;
          players_.erase(key);
          reply->Success();
          return;
        }
        try {
          reply->Success(players_.at(id)->Command(request.method_name(), request.arguments()));
        } catch (const winrt::hresult_error&) {
          reply->Error("media_unavailable");
        }
      });
      players_.emplace(id, std::move(player));
      result->Success(Value(texture));
    } catch (const winrt::hresult_error&) {
      result->Error("media_unavailable");
    }
  });
}

LocalMedia::~LocalMedia() {
  channel_.SetMethodCallHandler(nullptr);
}
