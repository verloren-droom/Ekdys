#include "media_texture.h"

#include <d3d11.h>
#include <windows.graphics.directx.direct3d11.interop.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Graphics.DirectX.Direct3D11.h>

#include <mutex>

using winrt::Windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
using winrt::Windows::Media::Playback::MediaPlayer;

struct MediaTexture::Frames {
  explicit Frames(FlutterDesktopEngineRef engine)
      : registrar(FlutterDesktopEngineGetTextureRegistrar(engine)) {
    winrt::com_ptr<IDXGIAdapter> adapter;
    if (!FlutterDesktopEngineGetGraphicsAdapter(engine, adapter.put())) {
      throw winrt::hresult_error(E_FAIL);
    }
    winrt::check_hresult(D3D11CreateDevice(
        adapter.get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        nullptr, 0, D3D11_SDK_VERSION, device.put(), nullptr, nullptr));
  }

  void Allocate(uint32_t width, uint32_t height) {
    D3D11_TEXTURE2D_DESC desc{};
    desc.Width = width;
    desc.Height = height;
    desc.MipLevels = 1;
    desc.ArraySize = 1;
    desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
    desc.MiscFlags = D3D11_RESOURCE_MISC_SHARED;
    winrt::com_ptr<ID3D11Texture2D> texture;
    winrt::check_hresult(device->CreateTexture2D(&desc, nullptr, texture.put()));
    auto dxgi = texture.as<IDXGISurface>();
    winrt::com_ptr<IInspectable> inspectable;
    winrt::check_hresult(CreateDirect3D11SurfaceFromDXGISurface(dxgi.get(), inspectable.put()));
    surface = inspectable.as<IDirect3DSurface>();
    HANDLE shared = nullptr;
    winrt::check_hresult(texture.as<IDXGIResource>()->GetSharedHandle(&shared));
    frame.struct_size = sizeof(frame);
    frame.handle = shared;
    frame.width = frame.visible_width = width;
    frame.height = frame.visible_height = height;
    frame.format = kFlutterDesktopPixelFormatBGRA8888;
    frame.release_callback = [](void* data) { static_cast<Frames*>(data)->mutex.unlock(); };
    frame.release_context = this;
  }

  void Present(const MediaPlayer& player) {
    std::lock_guard lock(mutex);
    if (retired || failed) return;
    try {
      const auto session = player.PlaybackSession();
      const auto width = session.NaturalVideoWidth();
      const auto height = session.NaturalVideoHeight();
      if (!width || !height) return;
      if (width != frame.width || height != frame.height) Allocate(width, height);
      player.CopyFrameToVideoSurface(surface);
      FlutterDesktopTextureRegistrarMarkExternalTextureFrameAvailable(registrar, id);
    } catch (const winrt::hresult_error&) {
      failed = true;
    }
  }

  static const FlutterDesktopGpuSurfaceDescriptor* Acquire(size_t, size_t, void* data) {
    auto& self = *static_cast<Frames*>(data);
    std::unique_lock lock(self.mutex);
    if (self.retired || !self.frame.handle || self.failed) return nullptr;
    // Flutter calls release_callback after opening the shared handle.
    lock.release();
    self.displayed = true;
    return &self.frame;
  }

  FlutterDesktopTextureRegistrarRef registrar;
  winrt::com_ptr<ID3D11Device> device;
  IDirect3DSurface surface{nullptr};
  FlutterDesktopGpuSurfaceDescriptor frame{};
  std::mutex mutex;
  int64_t id = -1;
  bool failed = false;
  bool retired = false;
  bool displayed = false;
};

MediaTexture::MediaTexture(FlutterDesktopEngineRef engine, const MediaPlayer& player)
    : frames_(std::make_shared<Frames>(engine)) {
  player.IsVideoFrameServerEnabled(true);
  subscription_ = player.VideoFrameAvailable(winrt::auto_revoke,
      [weak = std::weak_ptr(frames_)](const MediaPlayer& sender, const auto&) {
        if (auto frames = weak.lock()) frames->Present(sender);
      });
  FlutterDesktopTextureInfo info{};
  info.type = kFlutterDesktopGpuSurfaceTexture;
  auto& config = info.gpu_surface_config;
  config.struct_size = sizeof(config);
  config.type = kFlutterDesktopGpuSurfaceTypeDxgiSharedHandle;
  config.callback = Frames::Acquire;
  config.user_data = frames_.get();
  frames_->id = FlutterDesktopTextureRegistrarRegisterExternalTexture(frames_->registrar, &info);
  if (frames_->id < 0) throw winrt::hresult_error(E_FAIL);
}

MediaTexture::~MediaTexture() {
  subscription_.revoke();
  {
    std::lock_guard lock(frames_->mutex);
    frames_->retired = true;
  }
  // Retain the callback target until the raster thread releases the texture.
  FlutterDesktopTextureRegistrarUnregisterExternalTexture(frames_->registrar, frames_->id,
      [](void* data) { delete static_cast<std::shared_ptr<Frames>*>(data); },
      new std::shared_ptr<Frames>(frames_));
}

int64_t MediaTexture::id() const { return frames_->id; }

bool MediaTexture::ready() const {
  std::lock_guard lock(frames_->mutex);
  if (frames_->failed) throw winrt::hresult_error(E_FAIL);
  return frames_->displayed;
}
