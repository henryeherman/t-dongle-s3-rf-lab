// T-Dongle S3: read-only Wi-Fi & LAN diagnostic pocket tool + Pigweed HDLC RPC
// + multiplexed Zephyr shell over USB-Serial/JTAG.
#define PW_LOG_MODULE_NAME "main"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <string_view>

#include <zephyr/device.h>
#include <zephyr/drivers/gpio.h>
#include <zephyr/drivers/led_strip.h>
#include <zephyr/kernel.h>
#include <zephyr/net/net_if.h>
#include <zephyr/net/net_ip.h>

#include "ble_scanner.h"
#include "distance_estimator.h"
#include "dongle_state.h"
#include "ota_updater.h"
#include "pet_view.h"
#include "pw_chrono/system_clock.h"
#include "pw_log/log.h"
#include "pw_string/string_builder.h"
#include "pw_thread/sleep.h"
#include "rpc_server.h"
#include "screen.h"
#include "sd_storage.h"
#include "usb_drive.h"
#include "wifi_analyzer.h"

namespace {

using namespace std::chrono_literals;

constexpr auto kFramePeriod = 50ms;
constexpr int64_t kButtonDebounceMs = 50;
constexpr int64_t kLongPressMs = 900;
constexpr int64_t kAutoScanIntervalS = 12;

const device* const led_strip = DEVICE_DT_GET(DT_ALIAS(led_strip));
const gpio_dt_spec button = GPIO_DT_SPEC_GET(DT_ALIAS(sw0), gpios);
gpio_callback button_cb;
tdongle::DongleState* g_state_ptr = nullptr;
int64_t last_button_ms = -kButtonDebounceMs;
std::atomic<bool> g_btn_edge_seen{false};
std::atomic<bool> g_bg_log_busy{false};

k_work g_bg_scan_work;
k_work g_bg_ble_work;
k_work g_bg_log_work;
std::atomic<bool> g_fast_ble_track{false};

void BgScanWorkHandler(k_work*) {
  if (tdongle::RunWifiScan(6000) == 0 && g_state_ptr != nullptr) {
    g_state_ptr->NotifyUpdated();
  }
}

void BgBleWorkHandler(k_work*) {
  const int32_t dur_ms =
      g_fast_ble_track.load(std::memory_order_acquire) ? 1800 : 3000;
  if (tdongle::RunBleScan(dur_ms) == 0 && g_state_ptr != nullptr) {
    g_state_ptr->NotifyUpdated();
  }
}

void BgLogWorkHandler(k_work*) {
  if (tdongle::IsSdLogging()) {
    const auto link = tdongle::QueryLinkQuality(/*measure_gateway_rtt=*/false);
    tdongle::LogRfSnapshot(k_uptime_get() / 1000, link);
  }
  g_bg_log_busy.store(false, std::memory_order_release);
}

void OnButton(const device*, gpio_callback*, uint32_t) {
  const int64_t now_ms = k_uptime_get();
  if (now_ms - last_button_ms < kButtonDebounceMs) {
    return;
  }
  last_button_ms = now_ms;
  g_btn_edge_seen.store(true, std::memory_order_release);
}

void InitButton() {
  if (!gpio_is_ready_dt(&button) ||
      gpio_pin_configure_dt(&button, GPIO_INPUT) != 0 ||
      gpio_pin_interrupt_configure_dt(&button, GPIO_INT_EDGE_TO_ACTIVE) != 0) {
    PW_LOG_WARN("BOOT button unavailable");
    return;
  }
  gpio_init_callback(&button_cb, OnButton, BIT(button.pin));
  gpio_add_callback(button.port, &button_cb);
}

uint16_t RssiColor(int8_t rssi) {
  if (rssi >= -60) {
    return tdongle::color::kGreen;
  }
  if (rssi >= -75) {
    return tdongle::color::kYellow;
  }
  return tdongle::color::kRed;
}

struct ListScroller {
  static constexpr int kRowHeight = 16;
  static constexpr int kVisibleRows = 4;
  // Gentle smooth scroll: 1 px every 3 loop ticks (150 ms) = ~2.4 s per row.
  static constexpr uint32_t kTicksPerPixel = 3;
  // Pause 2.0 s (40 * 50 ms) at the top and bottom before scrolling/wrapping.
  static constexpr uint32_t kPauseTicks = 40;

  int scroll_px = 0;
  uint32_t sub_ticks = 0;
  uint32_t pause_ticks = kPauseTicks;

  void Reset() {
    scroll_px = 0;
    sub_ticks = 0;
    pause_ticks = kPauseTicks;
  }

  // Advances by one 50 ms frame tick. Returns true if scroll_px changed.
  bool Tick(size_t item_count) {
    if (item_count <= kVisibleRows) {
      const bool changed = (scroll_px != 0);
      Reset();
      return changed;
    }
    const int max_scroll =
        static_cast<int>(item_count - kVisibleRows) * kRowHeight;
    if (scroll_px > max_scroll) {
      scroll_px = max_scroll;
      sub_ticks = 0;
      pause_ticks = kPauseTicks;
      return true;
    }
    if (pause_ticks > 0) {
      --pause_ticks;
      if (pause_ticks == 0 && scroll_px >= max_scroll) {
        Reset();
        return true;
      }
      return false;
    }
    if (++sub_ticks < kTicksPerPixel) {
      return false;
    }
    sub_ticks = 0;
    ++scroll_px;
    if (scroll_px >= max_scroll) {
      scroll_px = max_scroll;
      pause_ticks = kPauseTicks;
    }
    return true;
  }
};

void DrawScrollbar(tdongle::Screen& screen,
                   size_t item_count,
                   int scroll_px,
                   uint16_t thumb_color) {
  if (item_count <= ListScroller::kVisibleRows) {
    return;
  }
  constexpr int kTrackTop = 17;
  constexpr int kTrackH = tdongle::Screen::kHeight - kTrackTop - 1;  // 62 px
  const int total_h = static_cast<int>(item_count) * ListScroller::kRowHeight;
  const int max_scroll =
      static_cast<int>(item_count - ListScroller::kVisibleRows) *
      ListScroller::kRowHeight;
  const int thumb_h = std::clamp((kTrackH * 64) / total_h, 6, kTrackH);
  const int thumb_y =
      kTrackTop +
      (max_scroll > 0 ? (scroll_px * (kTrackH - thumb_h)) / max_scroll : 0);

  // Subtle 1 px track + 3 px thumb along the right margin (x = 157..159).
  screen.FillRect(158, kTrackTop, 1, kTrackH, tdongle::Rgb(45, 45, 45));
  screen.FillRect(157, thumb_y, 3, thumb_h, thumb_color);
}

void DrawOverview(tdongle::Screen& screen,
                  int64_t uptime_s,
                  const tdongle::DeviceSnapshot& snap,
                  const tdongle::LinkQualityData& link,
                  const tdongle::ChannelReportData& ch_rep) {
  using tdongle::Font;
  namespace color = tdongle::color;

  screen.Clear(color::kBlack);

  // Title bar: show IPv4 address on green once Wi-Fi is up, else app title.
  const std::string_view ip(snap.ipv4);
  const bool has_ip = !ip.empty();
  const std::string_view header =
      has_ip ? ip : std::string_view("Zephyr+Pigweed");
  const uint16_t bar_bg = has_ip ? tdongle::Rgb(0, 120, 40) : color::kBlue;
  screen.FillRect(0, 0, tdongle::Screen::kWidth, 16, bar_bg);
  screen.DrawText((tdongle::Screen::kWidth -
                   screen.TextWidth(header, Font::kSmall)) / 2,
                  0,
                  header,
                  Font::kSmall,
                  color::kWhite,
                  bar_bg);

  // Middle area: custom RPC message if set, otherwise centered uptime clock.
  const std::string_view msg(snap.display_message);
  if (!msg.empty()) {
    const int text_w = screen.TextWidth(msg, Font::kSmall);
    const int x = text_w < tdongle::Screen::kWidth
                      ? (tdongle::Screen::kWidth - text_w) / 2
                      : 0;
    screen.DrawText(x, 30, msg, Font::kSmall, color::kYellow);
  } else {
    pw::StringBuffer<16> clock;
    clock.Format("%02d:%02d:%02d",
                 int(uptime_s / 3600),
                 int(uptime_s / 60 % 60),
                 int(uptime_s % 60));
    screen.DrawText((tdongle::Screen::kWidth -
                     screen.TextWidth(clock.view(), Font::kMedium)) / 2,
                    26,
                    clock.view(),
                    Font::kMedium,
                    color::kYellow);
  }

  // Footer: BOOT counter on left + live RSSI or scanned AP count on right.
  pw::StringBuffer<16> btn;
  btn << "BOOT x" << snap.boot_presses;
  screen.DrawText(2, 62, btn.view(), Font::kSmall, color::kCyan);

  pw::StringBuffer<12> badge;
  uint16_t badge_color = color::kGray;
  if (link.connected) {
    badge.Format("%ddB", int(link.rssi));
    badge_color = RssiColor(link.rssi);
  } else if (ch_rep.valid) {
    badge.Format("AP:%u", unsigned(ch_rep.total_aps));
    badge_color = color::kGreen;
  }
  if (!badge.empty()) {
    const int x =
        tdongle::Screen::kWidth - screen.TextWidth(badge.view(), Font::kSmall) - 2;
    screen.DrawText(x, 62, badge.view(), Font::kSmall, badge_color);
  }
}

void DrawChannels(tdongle::Screen& screen,
                  const tdongle::ChannelReportData& rep) {
  using tdongle::Font;
  namespace color = tdongle::color;

  screen.Clear(color::kBlack);

  // Header bar.
  const uint16_t bar_bg = tdongle::Rgb(0, 70, 140);
  screen.FillRect(0, 0, tdongle::Screen::kWidth, 16, bar_bg);
  pw::StringBuffer<20> hdr;
  if (rep.valid) {
    hdr.Format("CH1-13 BEST:%u", unsigned(rep.best_channel));
  } else {
    hdr << "CH1-13 SCAN...";
  }
  screen.DrawText(2, 0, hdr.view(), Font::kSmall, color::kWhite, bar_bg);

  if (!rep.valid) {
    screen.DrawText(20, 34, "Scanning RF...", Font::kSmall, color::kYellow);
    return;
  }

  // Scale bars relative to max overlap_score (minimum floor 120 for readability).
  uint16_t max_score = 120;
  for (const auto& cs : rep.channels) {
    max_score = std::max(max_score, cs.overlap_score);
  }

  constexpr int kChartTop = 18;
  constexpr int kChartBottom = 61;
  constexpr int kMaxBarH = kChartBottom - kChartTop;
  constexpr int kBarW = 10;
  constexpr int kPitch = 12;
  constexpr int kStartX = 2;

  // Baseline.
  screen.FillRect(0, kChartBottom, tdongle::Screen::kWidth, 1, color::kGray);

  for (size_t i = 0; i < tdongle::kNumChannels; ++i) {
    const auto& cs = rep.channels[i];
    const int x = kStartX + static_cast<int>(i) * kPitch;
    const int bar_h =
        cs.overlap_score == 0
            ? 2
            : std::max(3, (int(cs.overlap_score) * kMaxBarH) / int(max_score));

    uint16_t bar_col = color::kGreen;
    if (cs.overlap_score >= 220) {
      bar_col = color::kRed;
    } else if (cs.overlap_score >= 90) {
      bar_col = color::kYellow;
    }
    screen.FillRect(x, kChartBottom - bar_h, kBarW, bar_h, bar_col);

    // Highlight non-overlapping 1 / 6 / 11 channels with a cyan tick below baseline.
    const uint8_t ch = cs.channel;
    if (ch == 1 || ch == 6 || ch == 11) {
      const uint16_t tick_col =
          (ch == rep.best_channel) ? color::kGreen : color::kCyan;
      screen.FillRect(x + 2, kChartBottom + 2, kBarW - 4, 2, tick_col);
    }
  }

  // Footer labels under 1, 6, 11 + total AP count.
  screen.DrawText(2, 65, "1", Font::kSmall, color::kCyan);
  screen.DrawText(62, 65, "6", Font::kSmall, color::kCyan);
  screen.DrawText(118, 65, "11", Font::kSmall, color::kCyan);
  if (rep.non_standard_aps > 0) {
    pw::StringBuffer<8> warn;
    warn.Format("!%u", unsigned(rep.non_standard_aps));
    screen.DrawText(140, 65, warn.view(), Font::kSmall, color::kRed);
  }
}

uint16_t WaterfallColor(uint8_t v) {
  struct Stop {
    uint8_t pos;
    uint8_t r;
    uint8_t g;
    uint8_t b;
  };
  static constexpr Stop kStops[] = {
      {0, 4, 6, 28},       // Quiet RF floor (deep navy)
      {43, 0, 60, 210},    // Low energy (royal blue)
      {85, 0, 215, 220},   // Mild (bright cyan)
      {128, 25, 230, 55},  // Moderate (emerald green)
      {170, 255, 225, 0},  // Busy (bright yellow)
      {213, 255, 45, 0},   // Congested (hot red)
      {255, 255, 240, 220},  // Peak (white-hot)
  };
  for (size_t i = 0; i + 1 < std::size(kStops); ++i) {
    if (v <= kStops[i + 1].pos) {
      const int span = kStops[i + 1].pos - kStops[i].pos;
      const int t = v - kStops[i].pos;
      const uint8_t r = static_cast<uint8_t>(
          kStops[i].r + ((kStops[i + 1].r - kStops[i].r) * t) / span);
      const uint8_t g = static_cast<uint8_t>(
          kStops[i].g + ((kStops[i + 1].g - kStops[i].g) * t) / span);
      const uint8_t b = static_cast<uint8_t>(
          kStops[i].b + ((kStops[i + 1].b - kStops[i].b) * t) / span);
      return tdongle::Rgb(r, g, b);
    }
  }
  return tdongle::color::kWhite;
}

uint16_t InterpolateChannelEnergy(const tdongle::WaterfallRow& row, int x) {
  // Channel centers match DrawChannels: cx(i) = 2 + i * 12 + 5 = 7 + i * 12.
  constexpr int kFirstCenter = 7;
  constexpr int kPitch = 12;
  constexpr int kLastCenter =
      kFirstCenter + static_cast<int>(tdongle::kNumChannels - 1) * kPitch;
  if (x <= kFirstCenter) {
    return row.energy[0];
  }
  if (x >= kLastCenter) {
    return row.energy[tdongle::kNumChannels - 1];
  }
  const int rel = x - kFirstCenter;
  const size_t idx = static_cast<size_t>(rel / kPitch);
  const int frac = rel % kPitch;
  return static_cast<uint16_t>(
      (int(row.energy[idx]) * (kPitch - frac) +
       int(row.energy[idx + 1]) * frac) /
      kPitch);
}

void DrawWaterfall(tdongle::Screen& screen,
                   const tdongle::ChannelReportData& rep) {
  using tdongle::Font;
  namespace color = tdongle::color;

  screen.Clear(color::kBlack);

  // Header bar (deep SDR indigo).
  const uint16_t bar_bg = tdongle::Rgb(25, 15, 95);
  screen.FillRect(0, 0, tdongle::Screen::kWidth, 16, bar_bg);
  pw::StringBuffer<20> hdr;
  if (rep.valid) {
    hdr.Format("WF:%-2u   BEST:%-2u",
               unsigned(rep.total_aps),
               unsigned(rep.best_channel));
  } else {
    hdr << "WF 2.4G SCAN...";
  }
  screen.DrawText(2, 0, hdr.view(), Font::kSmall, color::kWhite, bar_bg);

  constexpr int kVisibleSweeps = 18;  // 18 sweeps * 2 px = 36 px waterfall
  static tdongle::WaterfallRow rows[kVisibleSweeps];
  const size_t n = tdongle::GetWaterfallHistory(rows, kVisibleSweeps);

  if (!rep.valid || n == 0) {
    screen.DrawText(20, 36, "Sweeping 2.4G..", Font::kSmall, color::kCyan);
    return;
  }

  // Auto-scale peak across visible sweeps with a 240 floor so quiet bands stay
  // cool blue/cyan while crowded channels glow yellow/red/white.
  uint16_t peak = 240;
  for (size_t r = 0; r < n; ++r) {
    for (size_t ch = 0; ch < tdongle::kNumChannels; ++ch) {
      peak = std::max(peak, rows[r].energy[ch]);
    }
  }

  constexpr int kStartX = 2;
  constexpr int kEndX = 158;  // 156 px wide (Ch 1..13)
  constexpr int kSpecTop = 16;
  constexpr int kSpecBottom = 25;
  constexpr int kWfTop = 27;
  constexpr int kRowH = 2;

  // 1. Live instantaneous 2.4 GHz spectrum silhouette (y = 16..25).
  for (int x = kStartX; x < kEndX; ++x) {
    const uint16_t e = InterpolateChannelEnergy(rows[0], x);
    const uint8_t norm = static_cast<uint8_t>(
        std::min<uint32_t>(255u, (uint32_t(e) * 255u) / peak));
    const int h = (int(norm) * (kSpecBottom - kSpecTop)) / 255;
    const int top_y = kSpecBottom - h;
    if (h > 0) {
      screen.FillRect(x, top_y, 1, h + 1, tdongle::Rgb(15, 45, 75));
    }
    screen.SetPixel(x, top_y, WaterfallColor(norm));
  }
  screen.FillRect(0, kSpecBottom + 1, tdongle::Screen::kWidth, 1,
                  tdongle::Rgb(40, 40, 65));

  // 2. Scrolling thermal waterfall (y = 27..62, newest at top).
  for (size_t r = 0; r < n; ++r) {
    const int y = kWfTop + static_cast<int>(r) * kRowH;
    for (int x = kStartX; x < kEndX; ++x) {
      const uint16_t e = InterpolateChannelEnergy(rows[r], x);
      const uint8_t norm = static_cast<uint8_t>(
          std::min<uint32_t>(255u, (uint32_t(e) * 255u) / peak));
      const uint16_t c = WaterfallColor(norm);
      screen.SetPixel(x, y, c);
      screen.SetPixel(x, y + 1, c);
    }
  }

  // 3. Channel ticks (1 / 6 / 11) + axis labels + mini thermal legend bar.
  constexpr int kTickY = kWfTop + kVisibleSweeps * kRowH;  // y = 63
  for (uint8_t ch : {uint8_t(1), uint8_t(6), uint8_t(11)}) {
    const int cx = 2 + static_cast<int>(ch - 1) * 12 + 2;
    const uint16_t tick_col =
        (ch == rep.best_channel) ? color::kGreen : color::kCyan;
    screen.FillRect(cx, kTickY, 6, 2, tick_col);
  }

  screen.DrawText(2, 65, "1", Font::kSmall, color::kCyan);
  screen.DrawText(62, 65, "6", Font::kSmall, color::kCyan);
  screen.DrawText(118, 65, "11", Font::kSmall, color::kCyan);

  // Mini 16x6 heatmap scale legend at bottom right (x = 141..156, y = 69..74).
  for (int i = 0; i < 16; ++i) {
    const uint8_t v = static_cast<uint8_t>((i * 255) / 15);
    screen.FillRect(141 + i, 69, 1, 6, WaterfallColor(v));
  }
}

void DrawAps(tdongle::Screen& screen, int scroll_px) {
  using tdongle::Font;
  namespace color = tdongle::color;

  screen.Clear(color::kBlack);

  static tdongle::ApEntry aps[tdongle::kMaxAps];
  const size_t n = tdongle::GetCachedAps(aps, tdongle::kMaxAps);
  const auto rep = tdongle::GetChannelReport();

  const int max_scroll =
      n > ListScroller::kVisibleRows
          ? static_cast<int>(n - ListScroller::kVisibleRows) *
                ListScroller::kRowHeight
          : 0;
  const int clamped_scroll = std::clamp(scroll_px, 0, max_scroll);

  if (!rep.valid) {
    screen.DrawText(20, 38, "Scanning RF...", Font::kSmall, color::kYellow);
  } else if (n == 0) {
    screen.DrawText(20, 38, "No APs found", Font::kSmall, color::kGray);
  } else {
    // Draw scrolling rows first so the header bar cleanly clips pixels at y<16.
    for (size_t i = 0; i < n; ++i) {
      const int y = 16 + static_cast<int>(i) * ListScroller::kRowHeight -
                    clamped_scroll;
      if (y + ListScroller::kRowHeight <= 16) {
        continue;
      }
      if (y >= tdongle::Screen::kHeight) {
        break;
      }
      const auto& ap = aps[i];
      const std::string_view name =
          ap.hidden ? std::string_view("<hidden>") : std::string_view(ap.ssid);
      const std::string_view clipped = name.substr(0, 9);
      const int disp_rssi = std::clamp<int>(ap.rssi, -99, 0);

      pw::StringBuffer<18> line;
      line.Format("%-9.*s%2u %3d",
                  int(clipped.size()),
                  clipped.data(),
                  unsigned(ap.channel),
                  disp_rssi);
      screen.DrawText(0, y, line.view(), Font::kSmall, RssiColor(ap.rssi));
    }
    DrawScrollbar(screen, n, clamped_scroll, tdongle::Rgb(200, 120, 255));
  }

  // Header bar drawn last to mask smoothly scrolling rows underneath.
  const uint16_t bar_bg = tdongle::Rgb(70, 0, 120);
  screen.FillRect(0, 0, tdongle::Screen::kWidth, 16, bar_bg);
  pw::StringBuffer<20> hdr;
  if (!rep.valid) {
    hdr << "APs: SCANNING";
  } else if (n > ListScroller::kVisibleRows) {
    const size_t top_idx = std::min<size_t>(
        n, static_cast<size_t>((clamped_scroll + 8) / ListScroller::kRowHeight) + 1);
    pw::StringBuffer<8> pos;
    pos.Format("%u/%u", unsigned(top_idx), unsigned(n));
    hdr.Format("AP:%-5s CH dBm", pos.c_str());
  } else {
    hdr.Format("APs:%-4u CH dBm", unsigned(n));
  }
  screen.DrawText(0, 0, hdr.view(), Font::kSmall, color::kWhite, bar_bg);
}

void DrawLink(tdongle::Screen& screen, const tdongle::LinkQualityData& link) {
  using tdongle::Font;
  namespace color = tdongle::color;

  screen.Clear(color::kBlack);

  static int8_t hist[tdongle::kRssiHistorySize];
  const size_t count = tdongle::GetRssiHistory(hist, tdongle::kRssiHistorySize);
  const int8_t latest_rssi =
      link.connected ? link.rssi : (count > 0 ? hist[count - 1] : -100);

  // Header: SSID (or peak AP label) + live RSSI dBm.
  const uint16_t bar_bg =
      link.connected ? tdongle::Rgb(0, 100, 50) : tdongle::Rgb(80, 50, 0);
  screen.FillRect(0, 0, tdongle::Screen::kWidth, 16, bar_bg);
  pw::StringBuffer<18> hdr;
  if (link.connected) {
    const std::string_view ssid(link.ssid);
    const std::string_view s = ssid.substr(0, 10);
    hdr.Format("%-10.*s %3ddB", int(s.size()), s.data(), int(link.rssi));
  } else if (count > 0) {
    hdr.Format("PEAK AP   %3ddB", int(latest_rssi));
  } else {
    hdr << "RSSI MONITOR";
  }
  screen.DrawText(0, 0, hdr.view(), Font::kSmall, color::kWhite, bar_bg);

  // Scrolling RSSI sparkline (y = 18..60, -95 dBm at bottom to -30 dBm at top).
  constexpr int kTop = 18;
  constexpr int kBottom = 60;
  constexpr int kHeight = kBottom - kTop;
  // Subtle reference lines at -60 dBm (good) and -75 dBm (fair).
  const int ref_good = kBottom - ((-60 + 95) * kHeight) / 65;
  const int ref_fair = kBottom - ((-75 + 95) * kHeight) / 65;
  screen.FillRect(0, ref_good, tdongle::Screen::kWidth, 1,
                  tdongle::Rgb(0, 45, 0));
  screen.FillRect(0, ref_fair, tdongle::Screen::kWidth, 1,
                  tdongle::Rgb(50, 40, 0));
  screen.FillRect(0, kBottom, tdongle::Screen::kWidth, 1, color::kGray);

  constexpr int kColW = 3;
  const int start_x =
      tdongle::Screen::kWidth - static_cast<int>(count) * kColW - 2;
  for (size_t i = 0; i < count; ++i) {
    const int clamped = std::clamp<int>(hist[i], -95, -30);
    const int h = std::max(2, ((clamped + 95) * kHeight) / 65);
    const int x = start_x + static_cast<int>(i) * kColW;
    if (x >= 0) {
      screen.FillRect(x, kBottom - h, kColW - 1, h, RssiColor(hist[i]));
    }
  }

  // Footer: channel + LAN host count or hint.
  pw::StringBuffer<20> foot;
  if (link.connected) {
    foot.Format("CH%-2u LAN:%u",
                unsigned(link.channel),
                unsigned(link.lan_hosts_known));
    screen.DrawText(2, 63, foot.view(), Font::kSmall, color::kCyan);
  } else {
    screen.DrawText(2, 63, "Not connected", Font::kSmall, color::kGray);
  }
}

void DrawCircle(tdongle::Screen& screen, int cx, int cy, int r, uint16_t col) {
  if (r <= 0) {
    screen.SetPixel(cx, cy, col);
    return;
  }
  int x = r;
  int y = 0;
  int err = 1 - x;
  while (x >= y) {
    screen.SetPixel(cx + x, cy + y, col);
    screen.SetPixel(cx + y, cy + x, col);
    screen.SetPixel(cx - y, cy + x, col);
    screen.SetPixel(cx - x, cy + y, col);
    screen.SetPixel(cx - x, cy - y, col);
    screen.SetPixel(cx - y, cy - x, col);
    screen.SetPixel(cx + y, cy - x, col);
    screen.SetPixel(cx + x, cy - y, col);
    ++y;
    if (err < 0) {
      err += 2 * y + 1;
    } else {
      --x;
      err += 2 * (y - x) + 1;
    }
  }
}

uint16_t ZoneColor(tdongle::DistanceZone zone) {
  switch (zone) {
    case tdongle::DistanceZone::kImmediate:
    case tdongle::DistanceZone::kNear:
      return tdongle::color::kGreen;
    case tdongle::DistanceZone::kMid:
      return tdongle::color::kYellow;
    case tdongle::DistanceZone::kFar:
      return tdongle::color::kRed;
    case tdongle::DistanceZone::kUnknown:
    default:
      return tdongle::color::kGray;
  }
}

void DrawDistance(tdongle::Screen& screen, uint32_t anim_tick) {
  using tdongle::Font;
  namespace color = tdongle::color;

  screen.Clear(color::kBlack);

  const tdongle::DistanceSnapshot snap = tdongle::GetDistanceSnapshot();
  const uint16_t bar_bg = tdongle::Rgb(0, 85, 85);
  screen.FillRect(0, 0, tdongle::Screen::kWidth, 16, bar_bg);

  pw::StringBuffer<20> hdr;
  if (snap.valid) {
    const std::string_view lbl = std::string_view(snap.target_label).substr(0, 8);
    const int disp_rssi = std::clamp<int>(snap.rssi_raw, -99, 0);
    hdr.Format("%c:%-8.*s %3ddB",
               snap.is_ble ? 'B' : 'W',
               int(lbl.size()),
               lbl.data(),
               disp_rssi);
  } else {
    hdr << "DIST: SEARCHING";
  }
  screen.DrawText(0, 0, hdr.view(), Font::kSmall, color::kWhite, bar_bg);

  // Left half: animated concentric RF radar (center at 28, 48).
  constexpr int kCx = 28;
  constexpr int kCy = 48;
  const uint16_t dim_grid = tdongle::Rgb(14, 42, 46);
  screen.FillRect(kCx, kCy - 25, 1, 51, dim_grid);
  screen.FillRect(kCx - 25, kCy, 51, 1, dim_grid);

  const uint16_t zcol = ZoneColor(snap.zone);
  const uint16_t dim_ring = tdongle::Rgb(24, 55, 58);
  const bool near_or_closer =
      snap.zone == tdongle::DistanceZone::kImmediate ||
      snap.zone == tdongle::DistanceZone::kNear;
  const bool mid_or_closer =
      near_or_closer || snap.zone == tdongle::DistanceZone::kMid;

  DrawCircle(screen, kCx, kCy, 24, snap.valid ? zcol : dim_ring);
  DrawCircle(screen, kCx, kCy, 16, mid_or_closer ? zcol : dim_ring);
  DrawCircle(screen, kCx, kCy, 8, near_or_closer ? zcol : dim_ring);

  // Animated expanding radar sweep ring (~4 FPS).
  const int pulse_r = 4 + static_cast<int>(anim_tick % 10u) * 2;
  DrawCircle(screen, kCx, kCy, pulse_r, tdongle::Rgb(0, 155, 165));

  // Target center dot (pulses larger when Immediate).
  if (snap.valid) {
    const int dot_r =
        (snap.zone == tdongle::DistanceZone::kImmediate && (anim_tick % 2u == 0u))
            ? 2
            : 1;
    screen.FillRect(kCx - dot_r, kCy - dot_r, dot_r * 2 + 1, dot_r * 2 + 1, zcol);
  }

  if (!snap.valid) {
    screen.DrawText(64, 30, "Scanning", Font::kSmall, color::kCyan);
    tdongle::DrawMiniText(screen, 64, 50,
                          snap.config_kind == tdongle::DistanceTargetKind::kBle
                              ? "BLE TARGET..."
                              : "WIFI TARGET..",
                          color::kGray);
    return;
  }

  // Right half: big estimated distance in Font::kMedium (15x24).
  pw::StringBuffer<12> dist_str;
  if (snap.distance_cm < 1000u) {
    const unsigned tenths = (snap.distance_cm + 5u) / 10u;
    dist_str.Format("~%u.%um", tenths / 10u, tenths % 10u);
  } else {
    const unsigned whole = (snap.distance_cm + 50u) / 100u;
    dist_str.Format("~%um", whole);
  }
  screen.DrawText(62, 18, dist_str.view(), Font::kMedium, zcol);

  // Proximity zone + trend arrows.
  const char* zone_short = "FAR  ";
  if (snap.zone == tdongle::DistanceZone::kImmediate) {
    zone_short = "IMMED";
  } else if (snap.zone == tdongle::DistanceZone::kNear) {
    zone_short = "NEAR ";
  } else if (snap.zone == tdongle::DistanceZone::kMid) {
    zone_short = "MID  ";
  }
  screen.DrawText(62, 43, zone_short, Font::kSmall, zcol);

  const char* trend_sym = "==";
  uint16_t trend_col = color::kCyan;
  if (snap.trend == tdongle::DistanceTrend::kCloser) {
    trend_sym = "<<";
    trend_col = color::kGreen;
  } else if (snap.trend == tdongle::DistanceTrend::kFarther) {
    trend_sym = ">>";
    trend_col = tdongle::Rgb(255, 120, 0);
  }
  screen.DrawText(132, 43, trend_sym, Font::kSmall, trend_col);

  // Live proximity bar (x = 62..155, y = 61..66), pure integer scaling.
  constexpr int kBarX = 62;
  constexpr int kBarY = 61;
  constexpr int kBarW = 94;
  constexpr int kBarH = 6;
  screen.FillRect(kBarX, kBarY, kBarW, kBarH, tdongle::Rgb(26, 32, 36));
  const int clamped_x10 = std::clamp<int>(snap.rssi_ema_x10, -950, -350);
  const int fill_w = std::max(2, ((clamped_x10 + 950) * kBarW) / 600);
  screen.FillRect(kBarX, kBarY, fill_w, kBarH, zcol);

  // Compact 5x7 footer showing honest uncertainty band + environment.
  pw::StringBuffer<24> foot;
  const unsigned lo = (snap.min_distance_cm + 50u) / 100u;
  const unsigned hi = std::max(lo + 1u, (snap.max_distance_cm + 50u) / 100u);
  const char* env_short =
      snap.env == tdongle::DistanceEnv::kOpen
          ? "OPEN"
          : (snap.env == tdongle::DistanceEnv::kDense ? "DENSE" : "INDR");
  foot.Format("%u-%um %s", lo, hi, env_short);
  tdongle::DrawMiniText(screen, 62, 70, foot.view(), tdongle::Rgb(150, 175, 185));
}

void DrawHunt(tdongle::Screen& screen,
              uint32_t anim_tick,
              bool is_ble,
              const tdongle::HuntTargetConfig& hunt) {
  using tdongle::Font;
  namespace color = tdongle::color;

  screen.Clear(color::kBlack);

  const tdongle::DistanceSnapshot snap = tdongle::GetDistanceSnapshot();
  const uint16_t bar_bg =
      is_ble ? tdongle::Rgb(105, 0, 130) : tdongle::Rgb(145, 65, 0);
  screen.FillRect(0, 0, tdongle::Screen::kWidth, 16, bar_bg);

  pw::StringBuffer<20> hdr;
  if (snap.valid) {
    const std::string_view lbl = std::string_view(snap.target_label).substr(0, 8);
    const int disp_rssi = std::clamp<int>(snap.rssi_raw, -99, 0);
    hdr.Format("%c:%-8.*s %3ddB",
               is_ble ? 'B' : 'W',
               int(lbl.size()),
               lbl.data(),
               disp_rssi);
  } else {
    const char* name =
        hunt.label[0] != '\0' ? hunt.label : hunt.dist.target;
    const std::string_view clipped = std::string_view(name).substr(0, 10);
    hdr.Format("HUNT %-10.*s", int(clipped.size()), clipped.data());
  }
  screen.DrawText(0, 0, hdr.view(), Font::kSmall, color::kWhite, bar_bg);

  // Left half: animated concentric RF radar (center at 28, 48).
  constexpr int kCx = 28;
  constexpr int kCy = 48;
  const uint16_t dim_grid = tdongle::Rgb(28, 22, 46);
  screen.FillRect(kCx, kCy - 25, 1, 51, dim_grid);
  screen.FillRect(kCx - 25, kCy, 51, 1, dim_grid);

  const uint16_t zcol = ZoneColor(snap.zone);
  const uint16_t dim_ring = tdongle::Rgb(40, 32, 58);
  const bool near_or_closer =
      snap.zone == tdongle::DistanceZone::kImmediate ||
      snap.zone == tdongle::DistanceZone::kNear;
  const bool mid_or_closer =
      near_or_closer || snap.zone == tdongle::DistanceZone::kMid;

  DrawCircle(screen, kCx, kCy, 24, snap.valid ? zcol : dim_ring);
  DrawCircle(screen, kCx, kCy, 16, mid_or_closer ? zcol : dim_ring);
  DrawCircle(screen, kCx, kCy, 8, near_or_closer ? zcol : dim_ring);

  const int pulse_r = 4 + static_cast<int>(anim_tick % 10u) * 2;
  DrawCircle(screen, kCx, kCy, pulse_r,
             is_ble ? tdongle::Rgb(200, 90, 255) : tdongle::Rgb(255, 160, 40));

  if (snap.valid) {
    const int dot_r =
        (snap.zone == tdongle::DistanceZone::kImmediate && (anim_tick % 2u == 0u))
            ? 2
            : 1;
    screen.FillRect(kCx - dot_r, kCy - dot_r, dot_r * 2 + 1, dot_r * 2 + 1, zcol);
  }

  if (!snap.valid) {
    screen.DrawText(62, 26, "HUNTING..", Font::kSmall,
                    is_ble ? color::kCyan : color::kYellow);
    const std::string_view tgt = std::string_view(hunt.dist.target).substr(0, 14);
    tdongle::DrawMiniText(screen, 62, 46, tgt, color::kWhite);
    tdongle::DrawMiniText(screen, 62, 62,
                          is_ble ? "BLE BEACON" : "WIFI AP/CELL",
                          color::kGray);
    return;
  }

  // Right half: big estimated distance in Font::kMedium (15x24).
  pw::StringBuffer<12> dist_str;
  if (snap.distance_cm < 1000u) {
    const unsigned tenths = (snap.distance_cm + 5u) / 10u;
    dist_str.Format("~%u.%um", tenths / 10u, tenths % 10u);
  } else {
    const unsigned whole = (snap.distance_cm + 50u) / 100u;
    dist_str.Format("~%um", whole);
  }
  screen.DrawText(62, 18, dist_str.view(), Font::kMedium, zcol);

  // Proximity zone + trend arrows (or bright HANDOFF! flash for 2.5 s).
  const uint32_t now_ms = k_uptime_get_32();
  const bool recent_handoff =
      (snap.handoff_count > 0) &&
      ((now_ms - snap.last_handoff_ms) < 2500u);
  if (recent_handoff) {
    screen.DrawText(62, 43, "HANDOFF!", Font::kSmall, color::kCyan);
  } else {
    const char* zone_short = "FAR  ";
    if (snap.zone == tdongle::DistanceZone::kImmediate) {
      zone_short = "HOT!!";
    } else if (snap.zone == tdongle::DistanceZone::kNear) {
      zone_short = "WARM ";
    } else if (snap.zone == tdongle::DistanceZone::kMid) {
      zone_short = "MID  ";
    }
    screen.DrawText(62, 43, zone_short, Font::kSmall, zcol);

    const char* trend_sym = "==";
    uint16_t trend_col = color::kCyan;
    if (snap.trend == tdongle::DistanceTrend::kCloser) {
      trend_sym = "<<";
      trend_col = color::kGreen;
    } else if (snap.trend == tdongle::DistanceTrend::kFarther) {
      trend_sym = ">>";
      trend_col = tdongle::Rgb(255, 120, 0);
    }
    screen.DrawText(132, 43, trend_sym, Font::kSmall, trend_col);
  }

  // Live proximity bar.
  constexpr int kBarX = 62;
  constexpr int kBarY = 61;
  constexpr int kBarW = 94;
  constexpr int kBarH = 6;
  screen.FillRect(kBarX, kBarY, kBarW, kBarH, tdongle::Rgb(26, 32, 36));
  const int clamped_x10 = std::clamp<int>(snap.rssi_ema_x10, -950, -350);
  const int fill_w = std::max(2, ((clamped_x10 + 950) * kBarW) / 600);
  screen.FillRect(kBarX, kBarY, fill_w, kBarH, zcol);

  // Footer: Cell/Mesh count + handoff count when >1 matching node, else band.
  pw::StringBuffer<24> foot;
  if (snap.matched_count > 1 || snap.handoff_count > 0) {
    foot.Format("CELLS:%u HO:%u",
                unsigned(snap.matched_count),
                unsigned(snap.handoff_count));
    tdongle::DrawMiniText(screen, 62, 70, foot.view(), color::kCyan);
  } else {
    const unsigned lo = (snap.min_distance_cm + 50u) / 100u;
    const unsigned hi = std::max(lo + 1u, (snap.max_distance_cm + 50u) / 100u);
    const char* env_short =
        snap.env == tdongle::DistanceEnv::kOpen
            ? "OPEN"
            : (snap.env == tdongle::DistanceEnv::kDense ? "DENSE" : "INDR");
    foot.Format("%u-%um %s", lo, hi, env_short);
    tdongle::DrawMiniText(screen, 62, 70, foot.view(), tdongle::Rgb(150, 175, 185));
  }
}

void DrawBle(tdongle::Screen& screen, int scroll_px) {
  using tdongle::Font;
  namespace color = tdongle::color;

  screen.Clear(color::kBlack);

  static tdongle::BleDeviceEntry devs[tdongle::kMaxBleDevices];
  const size_t n = tdongle::GetCachedBleDevices(devs, tdongle::kMaxBleDevices);
  const bool scanned = tdongle::HasBleScanCompleted();

  const int max_scroll =
      n > ListScroller::kVisibleRows
          ? static_cast<int>(n - ListScroller::kVisibleRows) *
                ListScroller::kRowHeight
          : 0;
  const int clamped_scroll = std::clamp(scroll_px, 0, max_scroll);

  if (!scanned) {
    screen.DrawText(16, 38, "Scanning BLE..", Font::kSmall, color::kCyan);
  } else if (n == 0) {
    screen.DrawText(12, 38, "No BLE nearby", Font::kSmall, color::kGray);
  } else {
    // Draw scrolling rows first so the header bar cleanly clips pixels at y<16.
    for (size_t i = 0; i < n; ++i) {
      const int y = 16 + static_cast<int>(i) * ListScroller::kRowHeight -
                    clamped_scroll;
      if (y + ListScroller::kRowHeight <= 16) {
        continue;
      }
      if (y >= tdongle::Screen::kHeight) {
        break;
      }
      const auto& d = devs[i];
      std::string_view label;
      if (d.name[0] != '\0') {
        label = d.name;
      } else if (d.vendor[0] != '\0') {
        label = d.vendor;
      } else {
        // Show last 8 chars of MAC (e.g. "AA:BB:CC") when anonymous.
        label = std::string_view(d.addr_str).substr(9);
      }
      const std::string_view clipped = label.substr(0, 10);
      const char addr_flag = (d.addr_type_str[0] == 'p') ? 'P' : 'R';
      const int disp_rssi = std::clamp<int>(d.rssi, -99, 0);

      pw::StringBuffer<18> line;
      line.Format("%-10.*s%c %3d",
                  int(clipped.size()),
                  clipped.data(),
                  addr_flag,
                  disp_rssi);
      screen.DrawText(0, y, line.view(), Font::kSmall, RssiColor(d.rssi));
    }
    DrawScrollbar(screen, n, clamped_scroll, color::kCyan);
  }

  // Header bar drawn last to mask smoothly scrolling rows underneath.
  const uint16_t bar_bg = tdongle::Rgb(0, 90, 130);
  screen.FillRect(0, 0, tdongle::Screen::kWidth, 16, bar_bg);
  pw::StringBuffer<20> hdr;
  if (!scanned) {
    hdr << "BLE: SCANNING";
  } else if (n > ListScroller::kVisibleRows) {
    const size_t top_idx = std::min<size_t>(
        n, static_cast<size_t>((clamped_scroll + 8) / ListScroller::kRowHeight) + 1);
    pw::StringBuffer<8> pos;
    pos.Format("%u/%u", unsigned(top_idx), unsigned(n));
    hdr.Format("BLE %-5s T dBm", pos.c_str());
  } else {
    hdr.Format("BLE:%-5u T dBm", unsigned(n));
  }
  screen.DrawText(0, 0, hdr.view(), Font::kSmall, color::kWhite, bar_bg);
}

void DrawCurrentView(tdongle::Screen& screen,
                     int64_t uptime_s,
                     const tdongle::DeviceSnapshot& snap,
                     const tdongle::LinkQualityData& link,
                     tdongle::PetMood mood,
                     uint32_t pet_anim_tick,
                     uint32_t unique_aps_met,
                     int ap_scroll_px,
                     int ble_scroll_px,
                     const char* toast_text,
                     uint16_t toast_bg) {
  const tdongle::ChannelReportData ch_rep = tdongle::GetChannelReport();
  screen.Lock();
  switch (snap.active_view) {
    case tdongle::DisplayView::kPet:
      tdongle::DrawPetView(screen,
                           snap.pet_species,
                           mood,
                           pet_anim_tick,
                           link,
                           ch_rep,
                           unique_aps_met);
      break;
    case tdongle::DisplayView::kChannels:
      DrawChannels(screen, ch_rep);
      break;
    case tdongle::DisplayView::kWaterfall:
      DrawWaterfall(screen, ch_rep);
      break;
    case tdongle::DisplayView::kAps:
      DrawAps(screen, ap_scroll_px);
      break;
    case tdongle::DisplayView::kLink:
      DrawLink(screen, link);
      break;
    case tdongle::DisplayView::kDistance:
      DrawDistance(screen, pet_anim_tick);
      break;
    case tdongle::DisplayView::kHuntWifi:
      DrawHunt(screen, pet_anim_tick, /*is_ble=*/false,
               tdongle::GetHuntWifiConfig());
      break;
    case tdongle::DisplayView::kHuntBle:
      DrawHunt(screen, pet_anim_tick, /*is_ble=*/true,
               tdongle::GetHuntBleConfig());
      break;
    case tdongle::DisplayView::kBle:
      DrawBle(screen, ble_scroll_px);
      break;
    case tdongle::DisplayView::kOverview:
    default:
      DrawOverview(screen, uptime_s, snap, link, ch_rep);
      break;
  }
  // Tiny pulsing red REC dot in top-right corner while SD CSV logging is active.
  if (tdongle::IsSdLogging() && ((uptime_s & 1) == 0)) {
    screen.FillRect(tdongle::Screen::kWidth - 5, 2, 4, 4, tdongle::color::kRed);
  }
  // Optional transient toast banner (e.g. "SHOT SAVED" on long-press BOOT).
  if (toast_text != nullptr && toast_text[0] != '\0') {
    const int tw = screen.TextWidth(toast_text, tdongle::Font::kSmall);
    const int x = std::max(0, (tdongle::Screen::kWidth - tw) / 2);
    screen.FillRect(0, tdongle::Screen::kHeight - 18, tdongle::Screen::kWidth,
                    18, toast_bg);
    screen.DrawText(x, tdongle::Screen::kHeight - 17, toast_text,
                    tdongle::Font::kSmall, tdongle::color::kBlack, toast_bg);
  }
  const pw::Status status = screen.Flush();
  screen.Unlock();
  if (!status.ok()) {
    PW_LOG_WARN("Frame flush failed: %s", status.str());
  }
}

}  // namespace

int main() {
  static tdongle::DongleState state;
  // Static: the 25 KiB framebuffer must not live on main's stack.
  static tdongle::Screen screen;
  g_state_ptr = &state;

  const bool screen_ok = screen.Init().ok();
  if (!screen_ok) {
    PW_LOG_ERROR("Screen init failed; running without display");
  }

  // If USB Drive Mode was requested via RPC before reboot, enter Composite USB
  // Mass Storage + CDC-ACM RPC mode BEFORE initializing Wi-Fi/BLE/FatFS.
  if (tdongle::ConsumeUsbDriveBootRequest()) {
    tdongle::RunUsbDriveMode(state, screen);
  }

  tdongle_usb_restore_jtag_phy();

  k_work_init(&g_bg_scan_work, BgScanWorkHandler);
  k_work_init(&g_bg_ble_work, BgBleWorkHandler);
  k_work_init(&g_bg_log_work, BgLogWorkHandler);

  tdongle::InitWifiAnalyzer();
  tdongle::InitBleScanner();
  tdongle::InitSdStorage(state);
  // Auto-apply /SD:/update.bin if present on boot (reboots into MCUboot swap).
  if (tdongle::CheckAndApplyBootSdUpdate(screen)) {
    while (true) {
      k_msleep(100);
    }
  }
  tdongle::InitOtaUpdater();
  tdongle::StartRpcServer(state, screen);

  PW_LOG_INFO("T-Dongle S3 booting");

  const bool led_ok = device_is_ready(led_strip);
  if (!led_ok) {
    PW_LOG_WARN("LED strip not ready");
  }
  InitButton();

  const auto start = pw::chrono::SystemClock::now();
  auto next_tick = start;
  uint32_t loop_tick = 0;
  int64_t last_uptime_s = -1;
  int64_t last_auto_scan_s = -kAutoScanIntervalS;
  int64_t last_auto_ble_s = -kAutoScanIntervalS;
  int64_t last_sd_log_s = -60;
  uint32_t last_excited_ms = 0;
  uint32_t last_presses = 0;
  uint32_t last_unique_aps = 0;
  uint32_t last_version = state.Version() - 1;
  bool btn_held = false;
  bool btn_long_fired = false;
  int64_t btn_hold_start_ms = 0;
  char toast_text[24] = {};
  uint16_t toast_bg = tdongle::color::kGreen;
  int64_t toast_until_ms = 0;
  bool toast_was_active = false;
  pw::StringBuffer<NET_IPV4_ADDR_LEN> last_ip;
  tdongle::LinkQualityData cached_link{};
  tdongle::PetMood current_mood = tdongle::PetMood::kCurious;
  tdongle::DisplayView last_view = state.ActiveView();
  ListScroller ap_scroller;
  ListScroller ble_scroller;

  while (true) {
    const auto elapsed = pw::chrono::SystemClock::now() - start;
    const int64_t uptime_s =
        std::chrono::duration_cast<std::chrono::seconds>(elapsed).count();
    const int64_t now64_ms = k_uptime_get();
    const uint32_t now_ms = static_cast<uint32_t>(now64_ms);

    // Handle BOOT button: short press cycles views, long press (>=900ms)
    // snaps a 24-bit BMP screenshot to /SD:/shots/.
    bool toast_triggered = false;
    if (gpio_is_ready_dt(&button)) {
      const bool pressed_now = (gpio_pin_get_dt(&button) > 0);
      if (pressed_now) {
        g_btn_edge_seen.store(false, std::memory_order_relaxed);
        if (!btn_held) {
          btn_held = true;
          btn_long_fired = false;
          btn_hold_start_ms = now64_ms;
        } else if (!btn_long_fired && (now64_ms - btn_hold_start_ms) >= kLongPressMs) {
          btn_long_fired = true;
          state.IncrementBootPresses();
          const auto shot = tdongle::SaveLcdScreenshot(screen);
          if (shot.ok) {
            std::snprintf(toast_text, sizeof(toast_text), "SHOT SAVED!");
            toast_bg = tdongle::color::kGreen;
          } else {
            std::snprintf(toast_text, sizeof(toast_text), "NO SD CARD");
            toast_bg = tdongle::color::kRed;
          }
          toast_until_ms = now64_ms + 1500;
          toast_triggered = true;
        }
      } else {
        if (btn_held) {
          if (!btn_long_fired) {
            state.IncrementBootPresses();
            state.CycleView();
          }
          btn_held = false;
        } else if (g_btn_edge_seen.exchange(false, std::memory_order_acq_rel)) {
          state.IncrementBootPresses();
          state.CycleView();
        }
      }
    }

    const uint32_t presses = state.BootPresses();
    const bool presses_changed = presses != last_presses;
    if (presses_changed) {
      PW_LOG_INFO("BOOT pressed (%u total, view=%u)",
                  unsigned(presses),
                  unsigned(state.ActiveView()));
      last_presses = presses;
    }

    const bool second_tick = uptime_s != last_uptime_s;
    bool ip_changed = false;
    if (second_tick) {
      cached_link = tdongle::QueryLinkQuality(/*measure_gateway_rtt=*/false);
      const std::string_view cur_ip(cached_link.ipv4);
      if (cur_ip != last_ip.view()) {
        state.SetIpv4(cur_ip);
        last_ip.clear();
        last_ip << cur_ip;
        ip_changed = true;
      }

      // Feed the RSSI sparkline and RF distance estimator once per second.
      if (cached_link.connected) {
        tdongle::RecordRssiSample(cached_link.rssi);
      } else {
        tdongle::ApEntry top{};
        if (tdongle::GetCachedAps(&top, 1) == 1) {
          tdongle::RecordRssiSample(top.rssi);
        }
      }
      // Sync persistent Hunt target override before updating estimator.
      const auto view = state.ActiveView();
      if (view == tdongle::DisplayView::kHuntWifi) {
        const auto h = tdongle::GetHuntWifiConfig();
        tdongle::SetDistanceHuntOverride(h.enabled, h.dist);
      } else if (view == tdongle::DisplayView::kHuntBle) {
        const auto h = tdongle::GetHuntBleConfig();
        tdongle::SetDistanceHuntOverride(h.enabled, h.dist);
      } else {
        tdongle::SetDistanceHuntOverride(false, tdongle::DistanceConfig{});
      }
      tdongle::UpdateDistanceEstimator(cached_link);

      // Trigger background Wi-Fi scan on Pet / Channels / Waterfall / APs /
      // Distance (when tracking a non-connected Wi-Fi target) / Hunt Wi-Fi.
      const auto dist_cfg = tdongle::GetDistanceConfig();
      const bool dist_needs_wifi_scan =
          (view == tdongle::DisplayView::kHuntWifi) ||
          ((view == tdongle::DisplayView::kDistance) &&
           (dist_cfg.kind != tdongle::DistanceTargetKind::kBle) &&
           (!cached_link.connected ||
            (dist_cfg.kind == tdongle::DistanceTargetKind::kWifi &&
             dist_cfg.target[0] != '\0')));
      const bool dist_needs_ble_scan =
          (view == tdongle::DisplayView::kHuntBle) ||
          ((view == tdongle::DisplayView::kDistance) &&
           (dist_cfg.kind == tdongle::DistanceTargetKind::kBle));

      const int64_t scan_interval =
          (view == tdongle::DisplayView::kWaterfall)
              ? 2
              : (dist_needs_wifi_scan
                     ? 3
                     : ((view == tdongle::DisplayView::kPet)
                            ? 20
                            : kAutoScanIntervalS));
      if (!tdongle::IsWifiScanActive() && !tdongle::IsLanScanActive() &&
          !tdongle::IsBleScanActive() &&
          (view == tdongle::DisplayView::kPet ||
           view == tdongle::DisplayView::kChannels ||
           view == tdongle::DisplayView::kWaterfall ||
           view == tdongle::DisplayView::kAps ||
           dist_needs_wifi_scan) &&
          (!tdongle::HasScanCompleted() ||
           (uptime_s - last_auto_scan_s) >= scan_interval)) {
        last_auto_scan_s = uptime_s;
        k_work_submit(&g_bg_scan_work);
      }

      // Trigger background BLE scan on BLE view or Distance (BLE target) when stale.
      g_fast_ble_track.store(dist_needs_ble_scan, std::memory_order_release);
      const int64_t ble_interval = dist_needs_ble_scan ? 2 : kAutoScanIntervalS;
      if (!tdongle::IsLanScanActive() && !tdongle::IsWifiScanActive() &&
          !tdongle::IsBleScanActive() &&
          (view == tdongle::DisplayView::kBle || dist_needs_ble_scan) &&
          (!tdongle::HasBleScanCompleted() ||
           (uptime_s - last_auto_ble_s) >= ble_interval)) {
        last_auto_ble_s = uptime_s;
        k_work_submit(&g_bg_ble_work);
      }

      // Trigger periodic microSD CSV RF snapshot logging when enabled.
      if (tdongle::IsSdLogging() && !g_bg_log_busy.load(std::memory_order_acquire)) {
        const int64_t log_int =
            static_cast<int64_t>(tdongle::GetSdLogIntervalSeconds());
        if ((uptime_s - last_sd_log_s) >= log_int) {
          last_sd_log_s = uptime_s;
          g_bg_log_busy.store(true, std::memory_order_release);
          k_work_submit(&g_bg_log_work);
        }
      }
    }

    const uint32_t unique_aps = tdongle::GetUniqueBssidsSeen();
    if (unique_aps > last_unique_aps) {
      if (last_unique_aps > 0) {
        last_excited_ms = (now_ms == 0) ? 1u : now_ms;
      }
      last_unique_aps = unique_aps;
    }

    const tdongle::ChannelReportData ch_rep = tdongle::GetChannelReport();
    const tdongle::PetMood new_mood = tdongle::EvaluatePetMood(
        now_ms,
        state.LastBoopMs(),
        last_excited_ms,
        state.LastActivityMs(),
        cached_link,
        ch_rep);
    const bool mood_changed = (new_mood != current_mood);
    if (mood_changed) {
      current_mood = new_mood;
      state.SetPetMoodName(tdongle::PetMoodName(current_mood));
    }

    const uint32_t version = state.Version();
    const bool state_changed = version != last_version;
    const tdongle::DisplayView cur_view = state.ActiveView();
    if (cur_view != last_view) {
      if (cur_view == tdongle::DisplayView::kAps) {
        ap_scroller.Reset();
      } else if (cur_view == tdongle::DisplayView::kBle) {
        ble_scroller.Reset();
      }
      last_view = cur_view;
    }

    bool scroll_frame = false;
    if (cur_view == tdongle::DisplayView::kAps) {
      const size_t ap_count =
          ch_rep.valid
              ? std::min<size_t>(ch_rep.total_aps, tdongle::kMaxAps)
              : 0;
      scroll_frame = ap_scroller.Tick(ap_count);
    } else if (cur_view == tdongle::DisplayView::kBle) {
      const size_t ble_count =
          tdongle::HasBleScanCompleted()
              ? std::min<size_t>(tdongle::GetLastBleCount(),
                                 tdongle::kMaxBleDevices)
              : 0;
      scroll_frame = ble_scroller.Tick(ble_count);
    }

    const bool is_animated_view =
        cur_view == tdongle::DisplayView::kPet ||
        cur_view == tdongle::DisplayView::kDistance ||
        cur_view == tdongle::DisplayView::kHuntWifi ||
        cur_view == tdongle::DisplayView::kHuntBle;
    // Animate the pet sprite & distance radar smoothly at ~4 FPS (every 250ms).
    const bool pet_anim_frame = is_animated_view && ((loop_tick % 5u) == 0u);

    const bool toast_active = (now64_ms < toast_until_ms) && (toast_text[0] != '\0');
    const bool toast_expired = toast_was_active && !toast_active;
    toast_was_active = toast_active;

    if (screen_ok && (second_tick || presses_changed || ip_changed ||
                      state_changed || mood_changed || pet_anim_frame ||
                      scroll_frame || toast_triggered || toast_expired)) {
      const tdongle::DeviceSnapshot snap = state.Snapshot();
      DrawCurrentView(screen,
                      uptime_s,
                      snap,
                      cached_link,
                      current_mood,
                      loop_tick / 5u,
                      unique_aps,
                      ap_scroller.scroll_px,
                      ble_scroller.scroll_px,
                      toast_active ? toast_text : nullptr,
                      toast_bg);
      last_uptime_s = uptime_s;
      last_version = version;
    }

    if (led_ok) {
      const tdongle::DeviceSnapshot snap = state.Snapshot();
      led_rgb px{};
      if (snap.led_override) {
        px = led_rgb{.r = snap.led_r, .g = snap.led_g, .b = snap.led_b};
      } else if (cur_view == tdongle::DisplayView::kDistance ||
                 cur_view == tdongle::DisplayView::kHuntWifi ||
                 cur_view == tdongle::DisplayView::kHuntBle) {
        // Hot-or-cold proximity beacon: faster & greener as target gets closer!
        const auto d = tdongle::GetDistanceSnapshot();
        const bool is_hunt = (cur_view == tdongle::DisplayView::kHuntWifi ||
                              cur_view == tdongle::DisplayView::kHuntBle);
        uint32_t period = 32;
        uint8_t br = 0, bg = 0, bb = 18;
        if (d.valid) {
          switch (d.zone) {
            case tdongle::DistanceZone::kImmediate:
              period = 6;
              br = is_hunt ? 36 : 0; bg = 48; bb = is_hunt ? 36 : 8;
              break;
            case tdongle::DistanceZone::kNear:
              period = 12;
              br = 0; bg = 32; bb = 18;
              break;
            case tdongle::DistanceZone::kMid:
              period = 20;
              br = 28; bg = 22; bb = 0;
              break;
            case tdongle::DistanceZone::kFar:
            default:
              period = 32;
              br = 4; bg = 8; bb = 28;
              break;
          }
        }
        const uint32_t ph = loop_tick % period;
        const uint32_t half = period / 2u;
        const uint32_t tri = (ph < half) ? ph : (period - ph);
        const uint32_t scale = 25u + (tri * 75u) / std::max<uint32_t>(1u, half);
        px = led_rgb{
            .r = static_cast<uint8_t>((br * scale) / 100u),
            .g = static_cast<uint8_t>((bg * scale) / 100u),
            .b = static_cast<uint8_t>((bb * scale) / 100u),
        };
      } else {
        px = tdongle::PetMoodLedColor(current_mood, loop_tick);
      }
      led_strip_update_rgb(led_strip, &px, 1);
    }

    ++loop_tick;
    next_tick += kFramePeriod;
    pw::this_thread::sleep_until(next_tick);
  }
}
