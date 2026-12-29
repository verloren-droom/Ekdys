#include "local_media.h"

#include <gst/app/gstappsrc.h>

#include <algorithm>
#include <map>
#include <memory>
#include <mutex>
#include <string>

#include "media_texture.h"

namespace {
constexpr char kChannel[] = "app.ekdys/media";

FlMethodChannel* Channel(FlEngine* engine, const std::string& name) {
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  return fl_method_channel_new(fl_engine_get_binary_messenger(engine), name.c_str(),
                               FL_METHOD_CODEC(codec));
}

// FlMethodChannel registers itself even when used only to send messages.
// Remove the messenger entry as well as releasing the local reference.
class PlayerChannel {
 public:
  PlayerChannel(FlEngine* engine, const std::string& suffix)
      : name_(std::string(kChannel) + "/" + suffix),
        messenger_(fl_engine_get_binary_messenger(engine)),
        channel_(Channel(engine, name_)) {}
  ~PlayerChannel() {
    fl_binary_messenger_set_message_handler_on_channel(
        messenger_, name_.c_str(), nullptr, nullptr, nullptr);
    g_object_unref(channel_);
  }
  PlayerChannel(const PlayerChannel&) = delete;
  PlayerChannel& operator=(const PlayerChannel&) = delete;
  FlMethodChannel* get() const { return channel_; }

 private:
  const std::string name_;
  FlBinaryMessenger* messenger_;
  FlMethodChannel* channel_;
};

// GStreamer requests bytes on a streaming thread. Only the main context calls
// Flutter. A flushing seek invalidates any outstanding asynchronous reply.
class MediaInput : public std::enable_shared_from_this<MediaInput> {
 public:
  MediaInput(FlMethodChannel* channel, int64_t id, int64_t size, guint block_bytes,
             GstElement* pipeline)
      : channel_(channel), id_(id),
        source_(GST_APP_SRC(gst_bin_get_by_name(GST_BIN(pipeline), "input"))),
        size_(size) {
    gst_app_src_set_size(source_, size);
    gst_base_src_set_blocksize(GST_BASE_SRC(source_), block_bytes);
    GstAppSrcCallbacks callbacks{};
    callbacks.need_data = NeedData;
    callbacks.seek_data = Seek;
    gst_app_src_set_callbacks(source_, &callbacks, this, nullptr);
  }

  ~MediaInput() {
    // Player has joined the streaming threads by setting the pipeline to NULL.
    // This owner and Request both run on the main context.
    if (dispatch_) g_source_remove(dispatch_);
    GstAppSrcCallbacks callbacks{};
    gst_app_src_set_callbacks(source_, &callbacks, nullptr, nullptr);
    gst_object_unref(source_);
  }

  bool failed() const { return failed_; }

 private:
  struct Read {
    std::weak_ptr<MediaInput> input;
    uint64_t generation;
    int64_t offset;
    int64_t length;
  };

  static gboolean Seek(GstAppSrc*, guint64 offset, gpointer data) {
    auto& input = *static_cast<MediaInput*>(data);
    if (offset > static_cast<uint64_t>(input.size_)) return FALSE;
    std::lock_guard lock(input.mutex_);
    if (input.failed_) return FALSE;
    input.offset_ = static_cast<int64_t>(offset);
    ++input.generation_;
    input.pending_ = false;
    input.queued_.reset();
    return TRUE;
  }

  static void NeedData(GstAppSrc*, guint length, gpointer data) {
    auto& input = *static_cast<MediaInput*>(data);
    std::lock_guard lock(input.mutex_);
    if (input.failed_ || input.pending_) return;
    input.pending_ = true;
    const auto remaining = input.size_ - input.offset_;
    if (remaining == 0) {
      gst_app_src_end_of_stream(input.source_);
      return;
    }
    input.queued_ = std::make_unique<Read>(Read{input.weak_from_this(), input.generation_,
                                               input.offset_, std::min<int64_t>(length, remaining)});
    if (!input.dispatch_) {
      input.dispatch_ = g_idle_add_full(G_PRIORITY_DEFAULT, Request, data, nullptr);
    }
  }

  static gboolean Request(gpointer data) {
    auto& input = *static_cast<MediaInput*>(data);
    std::unique_ptr<Read> read;
    {
      std::lock_guard lock(input.mutex_);
      input.dispatch_ = 0;
      read = std::move(input.queued_);
    }
    if (!read) return G_SOURCE_REMOVE;
    g_autoptr(FlValue) args = fl_value_new_list();
    fl_value_append_take(args, fl_value_new_int(input.id_));
    fl_value_append_take(args, fl_value_new_int(read->offset));
    fl_value_append_take(args, fl_value_new_int(read->length));
    fl_method_channel_invoke_method(input.channel_, "read", args, nullptr,
                                    Received, read.release());
    return G_SOURCE_REMOVE;
  }

  static void Received(GObject* object, GAsyncResult* result, gpointer data) {
    std::unique_ptr<Read> read(static_cast<Read*>(data));
    g_autoptr(FlMethodResponse) response = fl_method_channel_invoke_method_finish(
        FL_METHOD_CHANNEL(object), result, nullptr);
    auto input = read->input.lock();
    if (!input) return;
    std::lock_guard lock(input->mutex_);
    if (read->generation != input->generation_) return;
    FlValue* bytes = response ? fl_method_response_get_result(response, nullptr) : nullptr;
    const size_t count = bytes && fl_value_get_type(bytes) == FL_VALUE_TYPE_UINT8_LIST
                             ? fl_value_get_length(bytes) : 0;
    GstBuffer* buffer = count && count <= static_cast<size_t>(read->length)
                            ? gst_buffer_new_allocate(nullptr, count, nullptr) : nullptr;
    if (!buffer || gst_buffer_fill(buffer, 0, fl_value_get_uint8_list(bytes), count) != count) {
      if (buffer) gst_buffer_unref(buffer);
      input->failed_ = true;
      gst_app_src_end_of_stream(input->source_);
      return;
    }
    GST_BUFFER_OFFSET(buffer) = read->offset;
    input->offset_ += count;
    input->pending_ = false;
    const auto flow = gst_app_src_push_buffer(input->source_, buffer);
    if (flow != GST_FLOW_OK && flow != GST_FLOW_FLUSHING) input->failed_ = true;
  }

  FlMethodChannel* const channel_;  // Borrowed from Playback until all players close.
  const int64_t id_;
  GstAppSrc* source_;
  const int64_t size_;
  std::mutex mutex_;
  std::unique_ptr<Read> queued_;
  guint dispatch_ = 0;
  int64_t offset_ = 0;
  uint64_t generation_ = 0;
  bool pending_ = false;
  bool failed_ = false;
};

class Player;
using Players = std::map<int64_t, std::unique_ptr<Player>>;

class Player {
 public:
  Player(Players& players, int64_t id, FlEngine* engine)
      : players_(players), id_(id),
        registrar_(FL_TEXTURE_REGISTRAR(g_object_ref(fl_engine_get_texture_registrar(engine)))),
        controls_(engine, std::to_string(id)) {}

  ~Player() {
    if (watch_) g_source_remove(watch_);
    if (pipeline_) {
      gst_element_set_state(pipeline_, GST_STATE_NULL);
      gst_object_unref(pipeline_);
    }
    if (texture_) {
      fl_texture_registrar_unregister_texture(registrar_, texture_);
      g_object_unref(texture_);
    }
    g_object_unref(registrar_);
  }

  bool Open(FlMethodChannel* source, int64_t size, guint block_bytes, bool audio, bool video) {
    // Only fixed in-memory sources and the validated track types are accepted.
    std::string graph = "appsrc name=input stream-type=seekable format=bytes ! qtdemux name=tracks ";
    if (audio) {
      graph += "tracks.audio_0 ! queue ! audio/mpeg,mpegversion=4 ! decodebin "
               "! audioconvert ! audioresample ! autoaudiosink ";
    }
    if (video) {
      graph += "tracks.video_0 ! queue ! video/x-h264 ! decodebin ! videoconvert "
               "! video/x-raw,format=RGBA ! appsink name=output max-buffers=1 drop=true";
    }
    g_autoptr(GError) error = nullptr;
    pipeline_ = gst_parse_launch(graph.c_str(), &error);
    if (error || !pipeline_) return false;
    if (video) {
      g_autoptr(GstElement) output = gst_bin_get_by_name(GST_BIN(pipeline_), "output");
      texture_ = register_media_texture(registrar_, GST_APP_SINK(output));
      if (!texture_) return false;
    }
    input_ = std::make_shared<MediaInput>(source, id_, size, block_bytes, pipeline_);
    g_autoptr(GstBus) bus = gst_element_get_bus(pipeline_);
    watch_ = gst_bus_add_watch(bus, Message, this);
    fl_method_channel_set_method_call_handler(controls_.get(), Handle, this, nullptr);
    return SetState(GST_STATE_PAUSED);
  }

  int64_t texture_id() const { return texture_ ? fl_texture_get_id(texture_) : 0; }

 private:
  bool SetState(GstState state) {
    playing_ = state == GST_STATE_PLAYING;
    return gst_element_set_state(pipeline_, state) != GST_STATE_CHANGE_FAILURE;
  }

  static gboolean Message(GstBus*, GstMessage* message, gpointer data) {
    auto& self = *static_cast<Player*>(data);
    switch (GST_MESSAGE_TYPE(message)) {
      case GST_MESSAGE_ERROR:
        // Stop streaming before dropping the queued read and invalidating late replies.
        self.SetState(GST_STATE_NULL);
        self.input_.reset();
        self.watch_ = 0;
        return G_SOURCE_REMOVE;
      case GST_MESSAGE_ASYNC_DONE:
        self.ready_ = true;
        break;
      case GST_MESSAGE_EOS:
        self.ended_ = true;
        self.SetState(GST_STATE_PAUSED);
        break;
      default:
        break;
    }
    return G_SOURCE_CONTINUE;
  }

  bool Seek(int64_t position) {
    ended_ = false;
    return gst_element_seek_simple(pipeline_, GST_FORMAT_TIME,
        static_cast<GstSeekFlags>(GST_SEEK_FLAG_FLUSH | GST_SEEK_FLAG_ACCURATE),
        position * GST_MSECOND);
  }

  const char* Command(const char* method, FlValue* args, FlValue* result) {
    if (!input_ || input_->failed()) return "failed";
    if (texture_) {
      const int status = media_texture_status(texture_);
      if (status <= 0) return status < 0 ? "failed" : "loading";
    }
    gint64 duration = 0;
    if (!ready_ || !gst_element_query_duration(pipeline_, GST_FORMAT_TIME, &duration) ||
        duration <= 0) return "loading";
    duration = std::max<gint64>(duration / GST_MSECOND, 1);
    gint64 time = 0;
    if (gst_element_query_position(pipeline_, GST_FORMAT_TIME, &time)) {
      position_ = std::clamp<gint64>(time / GST_MSECOND, 0, duration);
    }
    if (ended_) position_ = duration;
    if (g_str_equal(method, "play")) {
      if (position_ == duration) {
        if (!Seek(0)) return "failed";
        position_ = 0;
      }
      if (!SetState(GST_STATE_PLAYING)) return "failed";
    } else if (g_str_equal(method, "pause")) {
      if (!SetState(GST_STATE_PAUSED)) return "failed";
    } else if (g_str_equal(method, "seek")) {
      if (!args || fl_value_get_type(args) != FL_VALUE_TYPE_INT) return "failed";
      const int64_t target = fl_value_get_int(args);
      if (target < 0 || target > duration || !Seek(target)) return "failed";
      position_ = target;
    } else if (!g_str_equal(method, "state")) {
      return "failed";
    }
    fl_value_set_string_take(result, "duration", fl_value_new_int(duration));
    fl_value_set_string_take(result, "position", fl_value_new_int(position_));
    fl_value_set_string_take(result, "playing", fl_value_new_bool(playing_));
    return "ready";
  }

  static void Handle(FlMethodChannel*, FlMethodCall* call, gpointer data) {
    auto& self = *static_cast<Player*>(data);
    const char* method = fl_method_call_get_name(call);
    if (g_str_equal(method, "dispose")) {
      const auto id = self.id_;
      self.players_.erase(id);
      fl_method_call_respond_success(call, nullptr, nullptr);
      return;
    }
    g_autoptr(FlValue) result = fl_value_new_map();
    const auto* status = self.Command(method, fl_method_call_get_args(call), result);
    fl_value_set_string_take(result, "status", fl_value_new_string(status));
    fl_method_call_respond_success(call, result, nullptr);
  }

  Players& players_;
  const int64_t id_;
  FlTextureRegistrar* registrar_;
  PlayerChannel controls_;
  std::shared_ptr<MediaInput> input_;
  GstElement* pipeline_ = nullptr;
  FlTexture* texture_ = nullptr;
  guint watch_ = 0;
  bool ready_ = false;
  bool playing_ = false;
  bool ended_ = false;
  int64_t position_ = 0;
};

struct Playback {
  explicit Playback(FlEngine* owner) : engine(owner), source(owner, "source") {}
  FlEngine* engine;
  PlayerChannel source;
  Players players;

  bool Create(FlValue* args, int64_t* texture) {
    if (!args || fl_value_get_type(args) != FL_VALUE_TYPE_MAP) return false;
    const auto field = [args](const char* key, FlValueType type) {
      auto* value = fl_value_lookup_string(args, key);
      return value && fl_value_get_type(value) == type ? value : nullptr;
    };
    auto* id = field("id", FL_VALUE_TYPE_INT);
    auto* size = field("size", FL_VALUE_TYPE_INT);
    auto* block = field("blockBytes", FL_VALUE_TYPE_INT);
    auto* audio = field("audio", FL_VALUE_TYPE_BOOL);
    auto* video = field("video", FL_VALUE_TYPE_BOOL);
    if (!block || fl_value_get_int(block) <= 0 || fl_value_get_int(block) > G_MAXUINT ||
        !id || !size || !audio || !video || fl_value_get_int(id) <= 0 ||
        fl_value_get_int(size) <= 0 || (!fl_value_get_bool(audio) && !fl_value_get_bool(video)) ||
        !gst_init_check(nullptr, nullptr, nullptr)) return false;
    const auto key = fl_value_get_int(id);
    if (players.count(key)) return false;
    auto player = std::make_unique<Player>(players, key, engine);
    if (!player->Open(source.get(), fl_value_get_int(size), static_cast<guint>(fl_value_get_int(block)),
                      fl_value_get_bool(audio),
                      fl_value_get_bool(video))) return false;
    *texture = player->texture_id();
    players.emplace(key, std::move(player));
    return true;
  }
};
}  // namespace

void register_local_media(FlView* view) {
  auto* engine = fl_view_get_engine(view);
  g_autoptr(FlMethodChannel) channel = Channel(engine, kChannel);
  fl_method_channel_set_method_call_handler(channel,
      [](FlMethodChannel*, FlMethodCall* call, gpointer data) {
        int64_t texture = 0;
        if (!g_str_equal(fl_method_call_get_name(call), "create")) {
          fl_method_call_respond_not_implemented(call, nullptr);
        } else if (static_cast<Playback*>(data)->Create(fl_method_call_get_args(call), &texture)) {
          g_autoptr(FlValue) id = fl_value_new_int(texture);
          fl_method_call_respond_success(call, id, nullptr);
        } else {
          fl_method_call_respond_error(call, "media_unavailable", nullptr, nullptr, nullptr);
        }
      },
      new Playback(engine),
      [](gpointer data) { delete static_cast<Playback*>(data); });
}
