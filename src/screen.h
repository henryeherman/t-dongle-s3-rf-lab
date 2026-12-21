// Screen driver for the T-Dongle S3's 0.96" 160x80 ST7735R LCD.
//
// Zephyr's st7735r driver owns the SPI/panel bring-up (configured by the
// board devicetree). This class adds an RGB565 framebuffer in RAM, simple
// drawing primitives, and text using Zephyr's built-in bitmap fonts. Draw
// into the framebuffer, then call Flush() to push the frame to the panel.
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <string_view>

#include <zephyr/devicetree.h>
#include <zephyr/kernel.h>

#include "pw_status/status.h"

struct device;
struct cfb_font;

namespace tdongle {

// Packs 8-bit-per-channel RGB into RGB565.
constexpr uint16_t Rgb(uint8_t r, uint8_t g, uint8_t b) {
  return static_cast<uint16_t>(((r & 0xf8) << 8) | ((g & 0xfc) << 3) |
                               (b >> 3));
}

namespace color {
inline constexpr uint16_t kBlack = Rgb(0, 0, 0);
inline constexpr uint16_t kWhite = Rgb(255, 255, 255);
inline constexpr uint16_t kRed = Rgb(255, 0, 0);
inline constexpr uint16_t kGreen = Rgb(0, 255, 0);
inline constexpr uint16_t kBlue = Rgb(0, 0, 255);
inline constexpr uint16_t kYellow = Rgb(255, 220, 0);
inline constexpr uint16_t kCyan = Rgb(0, 220, 255);
inline constexpr uint16_t kGray = Rgb(90, 90, 90);
}  // namespace color

enum class Font {
  kSmall,   // 10x16 -> 16 columns x 5 rows
  kMedium,  // 15x24
  kLarge,   // 20x32
};

class Screen {
 public:
  static constexpr int kWidth = DT_PROP(DT_CHOSEN(zephyr_display), width);
  static constexpr int kHeight = DT_PROP(DT_CHOSEN(zephyr_display), height);

  Screen();

  // Checks the panel is ready, loads fonts, clears the display and turns it
  // on. Must be called before Flush() or text rendering.
  pw::Status Init();
  bool IsReady() const { return initialized_; }

  void Clear(uint16_t color);
  void SetPixel(int x, int y, uint16_t color);
  void FillRect(int x, int y, int w, int h, uint16_t color);

  // Draws `text` with its top-left corner at (x, y). Returns the x
  // coordinate just past the last glyph.
  int DrawText(int x,
               int y,
               std::string_view text,
               Font font,
               uint16_t fg,
               uint16_t bg = color::kBlack);

  // Width in pixels of `text` rendered in `font`.
  int TextWidth(std::string_view text, Font font) const;
  int FontHeight(Font font) const;

  // Sends the whole framebuffer to the panel.
  pw::Status Flush();

  // Thread-safe copy of one big-endian RGB565 row (kWidth * 2 bytes) for
  // host mirroring over Pigweed RPC.
  bool CopyRow(int y, uint8_t* out, size_t out_size) const;

  // Optional lock for drawing a full frame atomically with respect to CopyRow.
  void Lock() const { k_mutex_lock(&fb_mutex_, K_FOREVER); }
  void Unlock() const { k_mutex_unlock(&fb_mutex_); }

 private:
  const cfb_font* GetFont(Font font) const;

  const device* dev_;
  bool initialized_ = false;
  mutable k_mutex fb_mutex_{};
  std::array<const cfb_font*, 3> fonts_{};
  // Stored in big-endian RGB565 wire order for ST7735R over 8-bit SPI.
  std::array<uint16_t, kWidth * kHeight> fb_{};
};

}  // namespace tdongle
