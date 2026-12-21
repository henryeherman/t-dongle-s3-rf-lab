// Cute Pwnagotchi-inspired pixel-art RF companion (Kitten "Mochi" & Puppy
// "Biscuit") whose mood, animations, speech bubble, and APA102 LED glow react
// live to 2.4 GHz Wi-Fi and LAN telemetry.
#pragma once

#include <cstdint>
#include <string_view>

#include <zephyr/drivers/led_strip.h>

#include "dongle_state.h"
#include "screen.h"
#include "wifi_analyzer.h"

namespace tdongle {

enum class PetMood : uint8_t {
  kCurious = 0,
  kHappy = 1,
  kExcited = 2,
  kSniffing = 3,
  kStressed = 4,
  kWeak = 5,
  kSleepy = 6,
  kBooped = 7,
};

const char* PetMoodName(PetMood mood);

// Computes the pet's current mood from live RF, link, and interaction timers.
PetMood EvaluatePetMood(uint32_t now_ms,
                        uint32_t last_boop_ms,
                        uint32_t last_excited_ms,
                        uint32_t last_activity_ms,
                        const LinkQualityData& link,
                        const ChannelReportData& ch_rep);

// Computes a soft breathing RGB color for the onboard APA102 LED matching mood.
led_rgb PetMoodLedColor(PetMood mood, uint32_t anim_tick);

// Renders the animated pixel-art pet, speech bubble, and compact RF telemetry.
void DrawPetView(Screen& screen,
                 PetSpecies species,
                 PetMood mood,
                 uint32_t anim_tick,
                 const LinkQualityData& link,
                 const ChannelReportData& ch_rep,
                 uint32_t unique_aps_met);

// Draws compact 5x7 ASCII text (6 px horizontal pitch).
void DrawMiniText(Screen& screen,
                  int x,
                  int y,
                  std::string_view text,
                  uint16_t fg);

}  // namespace tdongle
