#include "sidebar_icon.h"

#include <cstdio>
#include <set>

namespace {
bool CheckIcon(double scale, bool collapsed, double center) {
  // Both integer and half-pixel centers occur when switching monitors or
  // maximizing. Sample the entire outline and a margin around it.
  std::set<int> shades;
  const int extent = static_cast<int>(std::ceil(9 * scale));
  for (int row = -extent; row <= extent; ++row) {
    for (int column = -extent; column <= extent; ++column) {
      const double x = column + center;
      const double y = row + center;
      const double a = SidebarIconCoverage(x, y, scale, collapsed);
      if (a != SidebarIconCoverage(x, -y, scale, collapsed)) return false;
      if (std::abs(y) >= 6 * scale && a != SidebarIconCoverage(-x, y, scale, collapsed)) {
        return false;  // The divider must not extend past the frame.
      }
      if ((std::abs(x) >= 8 * scale + 0.5 || std::abs(y) >= 7 * scale + 0.5) && a != 0) {
        return false;
      }
      shades.insert(static_cast<int>(255 * a + 0.5));
    }
  }
  return shades.size() >= 4 && SidebarIconCoverage(-2.5 * scale, 4.5 * scale, scale, collapsed)
                                    == (collapsed ? 0 : 1);
}
}  // namespace

int main() {
  for (int dpi : {96, 120, 144, 168, 192, 216, 240, 288, 384}) {
    for (bool collapsed : {false, true}) {
      if (!CheckIcon(dpi / 96.0, collapsed, 0) || !CheckIcon(dpi / 96.0, collapsed, 0.5)) {
        std::fprintf(stderr, "Invalid sidebar icon at %d DPI, collapsed=%d\n", dpi, collapsed);
        return 1;
      }
    }
  }
  return 0;
}
