#pragma once

#include <algorithm>
#include <cmath>

// Pixel centers are relative to the button center. Use the same 16 x 14
// point drawing as macOS, without rounding either path to device pixels.
inline double SidebarIconCoverage(double x, double y, double scale, bool collapsed) {
  constexpr double radius = 2.5;
  constexpr double stroke = 1.25;
  const double dx = std::max(0.0, std::abs(x) - (7 - radius) * scale);
  const double dy = std::max(0.0, std::abs(y) - (6 - radius) * scale);
  const double outline = std::abs(std::sqrt(dx * dx + dy * dy) - radius * scale);

  const double offset = x + (collapsed ? 4 : 2.5) * scale;
  const double end = std::max(0.0, std::abs(y) - (collapsed ? 3 : 6) * scale);
  const double divider = std::sqrt(offset * offset + end * end);

  // Blend the union once so the rounded ends cannot darken or overshoot
  // the frame. A one-device-pixel transition smooths fractional DPI edges.
  const double distance = std::min(outline, divider);
  return std::clamp(stroke * scale / 2 + 0.5 - distance, 0.0, 1.0);
}
