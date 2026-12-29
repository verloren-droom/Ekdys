using System;
using System.Runtime.InteropServices;
using System.Text;

public static class EkdysWindow {
  [StructLayout(LayoutKind.Sequential)]
  private struct Rect {
    public int Left, Top, Right, Bottom;
    public int Width => Right - Left;
    public int Height => Bottom - Top;
    public override string ToString() => $"({Left},{Top}) {Width}x{Height}";
  }
  [StructLayout(LayoutKind.Sequential)]
  private struct Point {
    public int X, Y;
  }
  [StructLayout(LayoutKind.Sequential)]
  private struct MonitorInfo {
    public int Size;
    public Rect Monitor, Work;
    public int Flags;
  }
  [StructLayout(LayoutKind.Sequential)]
  private struct NotifyIconIdentifier {
    public int Size;
    public IntPtr Window;
    public uint Id;
    public Guid Guid;
  }
  [DllImport("shell32.dll", ExactSpelling = true)]
  private static extern int Shell_NotifyIconGetRect(ref NotifyIconIdentifier icon, out Rect bounds);
  [DllImport("user32.dll")] private static extern IntPtr MonitorFromWindow(IntPtr window, uint flags);
  [DllImport("user32.dll")] private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
  [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr window, out Rect bounds);
  [DllImport("user32.dll", ExactSpelling = true)]
  private static extern bool GetMonitorInfoW(IntPtr monitor, ref MonitorInfo info);
  [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr window, int command);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr window);
  [DllImport("user32.dll")] private static extern bool IsWindowEnabled(IntPtr window);
  [DllImport("user32.dll")] private static extern bool GetClientRect(IntPtr window, out Rect bounds);
  [DllImport("user32.dll")] private static extern bool ClientToScreen(IntPtr window, ref Point origin);
  [DllImport("user32.dll")] private static extern IntPtr ChildWindowFromPointEx(IntPtr window, Point point, uint skip);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  private static extern IntPtr FindWindowEx(IntPtr window, IntPtr after, string name, string title);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  private static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, IntPtr l,
                                                  uint flags, uint timeout, out IntPtr result);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  private static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr w, StringBuilder text,
                                                  uint flags, uint timeout, out IntPtr result);
  [DllImport("dwmapi.dll")]
  private static extern int DwmGetWindowAttribute(IntPtr window, uint attribute, out Rect rect, int size);
  [DllImport("dwmapi.dll")] private static extern int DwmFlush();
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);

  public static bool FitsMonitorWorkArea(IntPtr window) {
    var previous = SetThreadDpiAwarenessContext(new IntPtr(-4)); // Per-monitor V2.
    if (previous == IntPtr.Zero) return false;
    try {
      var monitor = MonitorFromWindow(window, 2);
      var info = new MonitorInfo { Size = Marshal.SizeOf<MonitorInfo>() };
      return monitor != IntPtr.Zero && GetMonitorInfoW(monitor, ref info) &&
        GetWindowRect(window, out var bounds) &&
        bounds.Left >= info.Work.Left && bounds.Top >= info.Work.Top &&
        bounds.Right <= info.Work.Right && bounds.Bottom <= info.Work.Bottom;
    } finally {
      SetThreadDpiAwarenessContext(previous);
    }
  }

  public static IntPtr Sidebar(IntPtr window) {
    var button = FindWindowEx(window, IntPtr.Zero, "Button", null);
    return IsWindowVisible(button) && IsWindowEnabled(button) ? button : IntPtr.Zero;
  }

  public static string Label(IntPtr button) {
    var label = new StringBuilder(256);
    // WM_GETTEXT works for a button owned by another process.
    if (SendMessageTimeout(button, 0x000D, new IntPtr(label.Capacity), label, 2, 2000, out var copied) == IntPtr.Zero ||
        copied == IntPtr.Zero) throw new Exception("Missing sidebar accessibility label.");
    return label.ToString();
  }

  private static int Send(IntPtr window, uint message, int wParam = 0, int lParam = 0) {
    if (SendMessageTimeout(window, message, new IntPtr(wParam), new IntPtr(lParam), 2, 2000, out var result) == IntPtr.Zero)
      throw new Exception($"Window did not respond to message {message:X}.");
    return result.ToInt32();
  }

  public static void Click(IntPtr button) => Send(button, 0x00F5); // BM_CLICK

  public static bool HasTrayIcon(IntPtr window) {
    var icon = new NotifyIconIdentifier {
      Size = Marshal.SizeOf<NotifyIconIdentifier>(), Window = window, Id = 1
    };
    return Shell_NotifyIconGetRect(ref icon, out _) >= 0;
  }

  public static void CloseToTray(IntPtr window) => Send(window, 0x0010); // WM_CLOSE

  // NOTIFYICON_VERSION_4 packs the icon ID and NIN_KEYSELECT into lParam.
  public static void SelectTrayIcon(IntPtr window) =>
    Send(window, 0x8000 + 44, lParam: (1 << 16) | 0x0401);

  // ShowWindowAsync changes IsZoomed before both child windows have resized.
  // Wait for the system command handler to finish before reading geometry.
  public static void SetMaximized(IntPtr window, bool maximized) {
    Send(window, 0x0112, maximized ? 0xF030 : 0xF120); // WM_SYSCOMMAND
    // Frame bounds come from the compositor, after the window's own layout.
    if (IsZoomed(window) != maximized || DwmFlush() != 0)
      throw new Exception("Main window did not finish maximizing or restoring.");
  }

  private static void CheckHit(IntPtr window, int x, int y, int expected) {
    int hit = Send(window, 0x0084, lParam: (x & 0xffff) | (y << 16)); // WM_NCHITTEST
    if (hit != expected)
      throw new Exception($"Title bar hit at ({x},{y}) was {hit}, expected {expected}.");
  }

  public sealed class TitleBar {
    public int Width, Height, LeftEdge, RightEdge, ToggleCenter, CloseCenter;
    public int ToggleLeft, ToggleTop, ToggleWidth, ToggleHeight;
    public bool Maximized;
  }

  public static TitleBar CheckTitleBar(IntPtr window, IntPtr button) {
    const uint CaptionButtonBounds = 5, ExtendedFrameBounds = 9;
    var previous = SetThreadDpiAwarenessContext(new IntPtr(-4));
    if (previous == IntPtr.Zero) throw new Exception("Could not select physical coordinates.");
    try {
      var origin = new Point();
      if (!GetWindowRect(window, out var outer) || !GetClientRect(window, out var client) ||
          !ClientToScreen(window, ref origin) || !GetWindowRect(button, out var toggle) ||
          DwmGetWindowAttribute(window, CaptionButtonBounds, out var caption, Marshal.SizeOf<Rect>()) != 0 ||
          DwmGetWindowAttribute(window, ExtendedFrameBounds, out var frame, Marshal.SizeOf<Rect>()) != 0)
        throw new Exception("Windows did not report title bar bounds.");
      var middle = new Point { X = client.Width / 2, Y = client.Height / 2 };
      var view = ChildWindowFromPointEx(window, middle, 1);
      if (view == window || !GetWindowRect(view, out var content))
        throw new Exception("No Flutter content below the title bar.");
      bool maximized = IsZoomed(window);
      Console.WriteLine($"Maximized={maximized} window={outer} frame={frame} sidebar={toggle} content={content} caption(relative)={caption}");
      // Maximized windows extend all four borders beyond the work area.
      int bottomBorder = outer.Bottom - (origin.Y + client.Height);
      int visibleTop = origin.Y + (maximized ? bottomBorder : 0);
      int inset = toggle.Top - visibleTop;
      if (origin.Y != outer.Top || (maximized ? inset != 0 : inset <= 0) ||
          toggle.Left != origin.X + inset || toggle.Bottom != content.Top - inset ||
          toggle.Height <= 0 || toggle.Width < toggle.Height ||
          content.Left != origin.X || content.Width != client.Width || content.Bottom != origin.Y + client.Height ||
          toggle.Left < frame.Left || toggle.Top < frame.Top || content.Right > frame.Right ||
          caption.Width <= 0 || caption.Height <= 0 || toggle.Right >= outer.Left + caption.Left ||
          outer.Top + caption.Bottom > content.Top || outer.Left + caption.Right > outer.Right)
        throw new Exception("Sidebar, caption buttons or content are misplaced.");
      int y = toggle.Top + toggle.Height / 2;
      int toggleX = toggle.Left + toggle.Width / 2;
      int closeX = outer.Left + caption.Left + 5 * caption.Width / 6;
      CheckHit(window, toggleX, y, 1); // HTCLIENT
      CheckHit(window, origin.X + middle.X, y, 2); // HTCAPTION
      if (!maximized) {
        CheckHit(window, origin.X + middle.X, origin.Y + 1, 12); // HTTOP
        CheckHit(window, toggleX, visibleTop, 12);
        CheckHit(window, closeX, visibleTop, 12);
        CheckHit(window, content.Left - 1, y, 10); // HTLEFT
        CheckHit(window, content.Right, y, 11); // HTRIGHT
        CheckHit(window, content.Right, visibleTop, 14); // HTTOPRIGHT
      }
      // Probe on the same horizontal line as the sidebar icon. A cropped
      // caption can still have valid window handles and a non-empty rectangle.
      int[] buttons = {8, 9, 20}; // HTMINBUTTON, HTMAXBUTTON, HTCLOSE
      for (int i = 0; i < buttons.Length; ++i)
        CheckHit(window, outer.Left + caption.Left + (2 * i + 1) * caption.Width / 6, y, buttons[i]);
      return new TitleBar {
        Width = outer.Width, Height = content.Top - outer.Top, Maximized = maximized,
        ToggleLeft = toggle.Left - outer.Left, ToggleTop = toggle.Top - outer.Top,
        ToggleWidth = toggle.Width, ToggleHeight = toggle.Height,
        LeftEdge = content.Left - outer.Left - 1, RightEdge = content.Right - outer.Left,
        ToggleCenter = toggleX - outer.Left, CloseCenter = closeX - outer.Left
      };
    } finally {
      SetThreadDpiAwarenessContext(previous);
    }
  }
}
