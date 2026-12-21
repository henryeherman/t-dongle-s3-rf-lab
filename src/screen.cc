#define PW_LOG_MODULE_NAME "screen"

#include "screen.h"

#include <algorithm>
#include <cstring>

#include <zephyr/device.h>
#include <zephyr/display/cfb.h>
#include <zephyr/drivers/display.h>
#include <zephyr/sys/byteorder.h>
#include <zephyr/sys/iterable_sections.h>

#include "pw_log/log.h"

// Must be at global scope: STRUCT_SECTION_FOREACH declares the section's
// start/end linker symbols in the enclosing namespace.
static const cfb_font* FindFont(uint8_t height) {
  STRUCT_SECTION_FOREACH(cfb_font, f) {
    if (f->height == height && (f->caps & CFB_FONT_MONO_VPACKED)) {
      return f;
    }
  }
  return nullptr;
}

namespace tdongle {
namespace {

constexpr std::array<uint8_t, 3> kFontHeights = {16, 24, 32};

// ST7735R expects big-endian RGB565 over 8-bit SPI, and Zephyr's st7735r
// driver transmits framebuffer bytes verbatim without swapping.
uint16_t ToWireColor(uint16_t rgb565) { return sys_cpu_to_be16(rgb565); }

}  // namespace

Screen::Screen() : dev_(DEVICE_DT_GET(DT_CHOSEN(zephyr_display))) {
  k_mutex_init(&fb_mutex_);
}

pw::Status Screen::Init() {
  initialized_ = false;

  if (!device_is_ready(dev_)) {
    PW_LOG_ERROR("Display %s not ready", dev_->name);
    return pw::Status::Unavailable();
  }

  display_capabilities caps;
  display_get_capabilities(dev_, &caps);
  if (caps.x_resolution != kWidth || caps.y_resolution != kHeight) {
    PW_LOG_ERROR("Unexpected resolution %ux%u",
                 caps.x_resolution,
                 caps.y_resolution);
    return pw::Status::FailedPrecondition();
  }
  if (caps.current_pixel_format != PIXEL_FORMAT_RGB_565 &&
      caps.current_pixel_format != PIXEL_FORMAT_RGB_565X) {
    PW_LOG_ERROR("Unsupported pixel format 0x%x", caps.current_pixel_format);
    return pw::Status::Unimplemented();
  }

  // Zephyr's default CFB fonts live in an iterable section; pick by height.
  for (size_t i = 0; i < kFontHeights.size(); ++i) {
    fonts_[i] = FindFont(kFontHeights[i]);
  }
  if (std::find(fonts_.begin(), fonts_.end(), nullptr) != fonts_.end()) {
    PW_LOG_ERROR("Missing built-in fonts");
    return pw::Status::NotFound();
  }

  initialized_ = true;
  Clear(color::kBlack);
  if (pw::Status status = Flush(); !status.ok()) {
    initialized_ = false;
    return status;
  }
  display_blanking_off(dev_);
  PW_LOG_INFO("Display %s ready: %dx%d", dev_->name, kWidth, kHeight);
  return pw::OkStatus();
}

void Screen::Clear(uint16_t color) { fb_.fill(ToWireColor(color)); }

void Screen::SetPixel(int x, int y, uint16_t color) {
  if (x < 0 || y < 0 || x >= kWidth || y >= kHeight) {
    return;
  }
  fb_[y * kWidth + x] = ToWireColor(color);
}

void Screen::FillRect(int x, int y, int w, int h, uint16_t color) {
  const int x0 = std::max(x, 0);
  const int y0 = std::max(y, 0);
  const int x1 = std::min(x + w, kWidth);
  const int y1 = std::min(y + h, kHeight);
  if (x0 >= x1 || y0 >= y1) {
    return;
  }
  const uint16_t wire_color = ToWireColor(color);
  for (int row = y0; row < y1; ++row) {
    std::fill(&fb_[row * kWidth + x0], &fb_[row * kWidth + x1], wire_color);
  }
}

const cfb_font* Screen::GetFont(Font font) const {
  return fonts_[static_cast<size_t>(font)];
}

int Screen::FontHeight(Font font) const {
  const cfb_font* f = GetFont(font);
  return f != nullptr ? f->height : 0;
}

int Screen::TextWidth(std::string_view text, Font font) const {
  const cfb_font* f = GetFont(font);
  return f != nullptr ? static_cast<int>(text.size()) * f->width : 0;
}

int Screen::DrawText(int x,
                     int y,
                     std::string_view text,
                     Font font,
                     uint16_t fg,
                     uint16_t bg) {
  const cfb_font* f = GetFont(font);
  if (f == nullptr) {
    return x;
  }
  const int bytes_per_col = (f->height + 7) / 8;
  const int glyph_size = f->width * bytes_per_col;
  const auto* data = static_cast<const uint8_t*>(f->data);
  const uint16_t fg_wire = ToWireColor(fg);
  const uint16_t bg_wire = ToWireColor(bg);

  for (char raw_c : text) {
    uint8_t c = static_cast<uint8_t>(raw_c);
    if (c < f->first_char || c > f->last_char) {
      c = ('?' >= f->first_char && '?' <= f->last_char) ? '?' : f->first_char;
    }
    // MONO_VPACKED: column-major, LSB is the topmost pixel of each byte.
    const uint8_t* glyph = data + (c - f->first_char) * glyph_size;
    for (int gx = 0; gx < f->width; ++gx) {
      const int px = x + gx;
      if (px < 0 || px >= kWidth) {
        continue;
      }
      for (int gy = 0; gy < f->height; ++gy) {
        const int py = y + gy;
        if (py < 0 || py >= kHeight) {
          continue;
        }
        const bool on = glyph[gx * bytes_per_col + gy / 8] & (1u << (gy % 8));
        fb_[py * kWidth + px] = on ? fg_wire : bg_wire;
      }
    }
    x += f->width;
  }
  return x;
}

pw::Status Screen::Flush() {
  if (!initialized_) {
    return pw::Status::FailedPrecondition();
  }

  const display_buffer_descriptor desc = {
      .buf_size = sizeof(fb_),
      .width = kWidth,
      .height = kHeight,
      .pitch = kWidth,
      .frame_incomplete = false,
  };
  const int rc = display_write(dev_, 0, 0, &desc, fb_.data());
  if (rc != 0) {
    PW_LOG_ERROR("display_write failed: %d", rc);
    return pw::Status::Internal();
  }
  return pw::OkStatus();
}

bool Screen::CopyRow(int y, uint8_t* out, size_t out_size) const {
  constexpr size_t kRowBytes = static_cast<size_t>(kWidth) * sizeof(uint16_t);
  if (out == nullptr || y < 0 || y >= kHeight || out_size < kRowBytes) {
    return false;
  }
  k_mutex_lock(&fb_mutex_, K_FOREVER);
  std::memcpy(out, &fb_[static_cast<size_t>(y) * kWidth], kRowBytes);
  k_mutex_unlock(&fb_mutex_);
  return true;
}

}  // namespace tdongle
