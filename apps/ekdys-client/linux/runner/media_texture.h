#pragma once

#include <flutter_linux/flutter_linux.h>
#include <gst/app/gstappsink.h>

// The pipeline must be stopped before the texture is unregistered.
FlTexture* register_media_texture(FlTextureRegistrar* registrar, GstAppSink* sink);
// Negative on mapping failure, zero before presentation, positive after it.
int media_texture_status(FlTexture* texture);
