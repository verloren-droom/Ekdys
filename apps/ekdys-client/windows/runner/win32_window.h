#ifndef RUNNER_WIN32_WINDOW_H_
#define RUNNER_WIN32_WINDOW_H_

#include <windows.h>

#include <flutter_windows.h>
#include <memory>
#include <string>

// A class abstraction for a high DPI-aware Win32 Window. Intended to be
// inherited from by classes that wish to specialize with custom
// rendering and input handling
class Win32Window {
 public:
  struct Size {
    int width;
    int height;
  };

  enum class Role { main, preview, workspace };
  explicit Win32Window(Role role) : role_(role) {}
  virtual ~Win32Window();

  // Centers a hidden window on the current monitor using the requested logical
  // content size, bounded by the available work area.
  bool Create(const std::wstring& title, Size size);

  // Show the current window. Returns true if the window was successfully shown.
  bool Show();

  // Restore a minimized or hidden window and request foreground activation.
  static void Activate(HWND window);

  // Request activation on the UI thread of an existing main window.
  static bool RequestActivation();

  // Release OS resources associated with window.
  void Destroy();

  // The controller owns its view. Only the first controller owns the engine.
  bool AttachView(FlutterDesktopViewControllerRef controller);
  int64_t ViewId() const { return FlutterDesktopViewControllerGetViewId(controller_.get()); }
  HWND Content() const { return child_content_; }

  // Returns the backing Window handle to enable clients to set icon and other
  // window properties. Returns nullptr if the window has been destroyed.
  HWND GetHandle();

  // If true, closing this window will quit the application.
  void SetQuitOnClose(bool quit_on_close);

  // Return a RECT representing the bounds of the current client area.
  RECT GetClientArea();

 protected:
  const Role role_;
  FlutterDesktopEngineRef Engine() const {
    return FlutterDesktopViewControllerGetEngine(controller_.get());
  }

  // Processes and route salient window messages for mouse handling,
  // size change and DPI. Delegates handling of these to member overloads that
  // inheriting classes can handle.
  virtual LRESULT MessageHandler(HWND window,
                                 UINT const message,
                                 WPARAM const wparam,
                                 LPARAM const lparam) noexcept;

  // Called after the top-level window is created, allowing subclass
  // setup. Subclasses should return false if setup fails.
  virtual bool OnCreate();
  virtual int CaptionHeight() const { return 0; }

  // Called when Destroy is called.
  virtual void OnDestroy();

 private:
  const wchar_t* WindowClass() const;
  std::unique_ptr<FlutterDesktopViewController, decltype(&FlutterDesktopViewControllerDestroy)>
      controller_{nullptr, FlutterDesktopViewControllerDestroy};

  // OS callback called by message pump. Handles the WM_NCCREATE message which
  // is passed when the non-client area is being created and enables automatic
  // non-client DPI scaling so that the non-client area automatically
  // responds to changes in DPI. All other messages are handled by
  // MessageHandler.
  static LRESULT CALLBACK WndProc(HWND const window,
                                  UINT const message,
                                  WPARAM const wparam,
                                  LPARAM const lparam) noexcept;

  // Retrieves a class instance pointer for |window|
  static Win32Window* GetThisFromHandle(HWND const window) noexcept;

  // Update the window frame's theme to match the system theme.
  static void UpdateTheme(HWND const window);

  bool quit_on_close_ = false;
  bool shown_ = false;

  // window handle for top level window.
  HWND window_handle_ = nullptr;

  // window handle for hosted content.
  HWND child_content_ = nullptr;
};

#endif  // RUNNER_WIN32_WINDOW_H_
