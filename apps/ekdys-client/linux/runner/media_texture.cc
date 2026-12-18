#include "media_texture.h"

#include <gst/video/video.h>
#include <utility>

namespace {
struct MediaTexture {
  FlPixelBufferTexture parent;
  FlTextureRegistrar* registrar;
  GMutex mutex;
  GstSample* latest;
  GstVideoFrame mapped;
  gint status;
};
using MediaTextureClass = FlPixelBufferTextureClass;
G_DEFINE_TYPE(MediaTexture, media_texture, fl_pixel_buffer_texture_get_type())

// The compositor borrows the mapped frame until its next call. Slow rendering
// replaces the pending sample without accumulating a decoded frame queue.
gboolean CopyPixels(FlPixelBufferTexture* texture, const uint8_t** pixels,
                    uint32_t* width, uint32_t* height, GError** error) {
  auto* self = reinterpret_cast<MediaTexture*>(texture);
  g_mutex_lock(&self->mutex);
  GstSample* sample = std::exchange(self->latest, nullptr);
  g_mutex_unlock(&self->mutex);
  auto& frame = self->mapped;
  if (sample) {
    GstVideoInfo info{};
    if (frame.buffer) gst_video_frame_unmap(&frame);
    frame = {};
    const bool mapped = gst_video_info_from_caps(&info, gst_sample_get_caps(sample)) &&
        gst_video_frame_map(&frame, &info, gst_sample_get_buffer(sample), GST_MAP_READ);
    gst_sample_unref(sample);
    if (!mapped || GST_VIDEO_FRAME_PLANE_STRIDE(&frame, 0) !=
                       GST_VIDEO_FRAME_WIDTH(&frame) * 4) {
      if (mapped) gst_video_frame_unmap(&frame);
      frame = {};
      g_atomic_int_set(&self->status, -1);
      g_set_error_literal(error, G_IO_ERROR, G_IO_ERROR_FAILED, "Invalid RGBA media frame");
      return FALSE;
    }
    g_atomic_int_set(&self->status, 1);
  }
  if (!frame.buffer) {
    // Flutter can request the texture before decoder preroll.
    static const uint8_t empty[4] = {};
    *pixels = empty;
    *width = *height = 1;
    return TRUE;
  }
  *pixels = static_cast<const uint8_t*>(frame.data[0]);
  *width = GST_VIDEO_FRAME_WIDTH(&frame);
  *height = GST_VIDEO_FRAME_HEIGHT(&frame);
  return TRUE;
}

void Finalize(GObject* object) {
  auto* self = reinterpret_cast<MediaTexture*>(object);
  if (self->mapped.buffer) gst_video_frame_unmap(&self->mapped);
  if (self->latest) gst_sample_unref(self->latest);
  g_mutex_clear(&self->mutex);
  G_OBJECT_CLASS(media_texture_parent_class)->finalize(object);
}

void media_texture_class_init(MediaTextureClass* klass) {
  FL_PIXEL_BUFFER_TEXTURE_CLASS(klass)->copy_pixels = CopyPixels;
  G_OBJECT_CLASS(klass)->finalize = Finalize;
}

void media_texture_init(MediaTexture* self) {
  g_mutex_init(&self->mutex);
}

GstFlowReturn Present(gpointer data, GstSample* sample) {
  if (!sample) return GST_FLOW_FLUSHING;
  auto* self = static_cast<MediaTexture*>(data);
  g_mutex_lock(&self->mutex);
  auto* previous = std::exchange(self->latest, sample);
  g_mutex_unlock(&self->mutex);
  if (previous) gst_sample_unref(previous);
  fl_texture_registrar_mark_texture_frame_available(self->registrar, FL_TEXTURE(self));
  return GST_FLOW_OK;
}
}  // namespace

int media_texture_status(FlTexture* texture) {
  auto* self = reinterpret_cast<MediaTexture*>(texture);
  return g_atomic_int_get(&self->status);
}

FlTexture* register_media_texture(FlTextureRegistrar* registrar, GstAppSink* sink) {
  auto* texture = static_cast<MediaTexture*>(g_object_new(media_texture_get_type(), nullptr));
  texture->registrar = registrar;
  if (!fl_texture_registrar_register_texture(registrar, FL_TEXTURE(texture))) {
    g_object_unref(texture);
    return nullptr;
  }
  GstAppSinkCallbacks callbacks{};
  callbacks.new_preroll = [](GstAppSink* output, gpointer data) {
    return Present(data, gst_app_sink_pull_preroll(output));
  };
  callbacks.new_sample = [](GstAppSink* output, gpointer data) {
    return Present(data, gst_app_sink_pull_sample(output));
  };
  gst_app_sink_set_callbacks(sink, &callbacks, texture, nullptr);
  return FL_TEXTURE(texture);
}
