// Thread-safe shared device state between main's UI/LED loop and Pigweed RPC.
#pragma once

#include <atomic>
#include <cstdint>
#include <cstring>
#include <string_view>

#include <zephyr/kernel.h>

namespace tdongle {

enum class DisplayView : uint8_t {
  kOverview = 0,
  kChannels = 1,
  kAps = 2,
  kLink = 3,
  kPet = 4,
  kBle = 5,
  kWaterfall = 6,
  kDistance = 7,
  kHuntWifi = 8,
  kHuntBle = 9,
  kCount = 10,
};

enum class PetSpecies : uint8_t {
  kKitten = 0,
  kPuppy = 1,
};

struct DeviceSnapshot {
  uint32_t boot_presses = 0;
  bool led_override = false;
  uint8_t led_r = 0;
  uint8_t led_g = 0;
  uint8_t led_b = 0;
  char display_message[48] = {};
  char ipv4[16] = {};
  DisplayView active_view = DisplayView::kPet;
  PetSpecies pet_species = PetSpecies::kKitten;
  char pet_mood[16] = {};
};

class DongleState {
 public:
  DongleState() {
    k_mutex_init(&mutex_);
    std::strcpy(pet_mood_, "curious");
  }

  void IncrementBootPresses() {
    boot_presses_.fetch_add(1, std::memory_order_relaxed);
    TouchActivity();
  }

  uint32_t BootPresses() const {
    return boot_presses_.load(std::memory_order_relaxed);
  }

  uint32_t Version() const { return version_.load(std::memory_order_acquire); }

  void NotifyUpdated() { version_.fetch_add(1, std::memory_order_release); }

  void TouchActivity() {
    last_activity_ms_.store(k_uptime_get_32(), std::memory_order_release);
  }

  uint32_t LastActivityMs() const {
    return last_activity_ms_.load(std::memory_order_acquire);
  }

  void Boop() {
    const uint32_t now = k_uptime_get_32();
    last_boop_ms_.store(now == 0 ? 1u : now, std::memory_order_release);
    last_activity_ms_.store(now, std::memory_order_release);
    version_.fetch_add(1, std::memory_order_release);
  }

  uint32_t LastBoopMs() const {
    return last_boop_ms_.load(std::memory_order_acquire);
  }

  void SetPetSpecies(PetSpecies species) {
    pet_species_.store(static_cast<uint8_t>(species), std::memory_order_release);
    TouchActivity();
    version_.fetch_add(1, std::memory_order_release);
  }

  PetSpecies GetPetSpecies() const {
    return static_cast<PetSpecies>(
        pet_species_.load(std::memory_order_acquire));
  }

  void SetPetMoodName(const char* name) {
    k_mutex_lock(&mutex_, K_FOREVER);
    std::strncpy(pet_mood_, name != nullptr ? name : "curious",
                 sizeof(pet_mood_) - 1);
    pet_mood_[sizeof(pet_mood_) - 1] = '\0';
    k_mutex_unlock(&mutex_);
  }

  void SetView(DisplayView view) {
    const uint8_t v =
        static_cast<uint8_t>(view) % static_cast<uint8_t>(DisplayView::kCount);
    active_view_.store(v, std::memory_order_release);
    TouchActivity();
    version_.fetch_add(1, std::memory_order_release);
  }

  DisplayView ActiveView() const {
    return static_cast<DisplayView>(
        active_view_.load(std::memory_order_acquire));
  }

  void SetHuntEnabled(bool wifi, bool ble) {
    hunt_wifi_enabled_.store(wifi, std::memory_order_release);
    hunt_ble_enabled_.store(ble, std::memory_order_release);
    const DisplayView cur = ActiveView();
    if ((cur == DisplayView::kHuntWifi && !wifi) ||
        (cur == DisplayView::kHuntBle && !ble)) {
      active_view_.store(static_cast<uint8_t>(DisplayView::kPet),
                         std::memory_order_release);
    }
    version_.fetch_add(1, std::memory_order_release);
  }

  bool HuntWifiEnabled() const {
    return hunt_wifi_enabled_.load(std::memory_order_acquire);
  }

  bool HuntBleEnabled() const {
    return hunt_ble_enabled_.load(std::memory_order_acquire);
  }

  void CycleView() {
    // Cycle order: Pet -> Overview -> Channels -> Waterfall -> APs -> Link ->
    // Distance -> BLE -> [HuntWifi if SD file present] -> [HuntBle if SD file
    // present] -> Pet.
    const DisplayView cur = ActiveView();
    const bool hw = HuntWifiEnabled();
    const bool hb = HuntBleEnabled();
    DisplayView next = DisplayView::kPet;
    switch (cur) {
      case DisplayView::kPet:
        next = DisplayView::kOverview;
        break;
      case DisplayView::kOverview:
        next = DisplayView::kChannels;
        break;
      case DisplayView::kChannels:
        next = DisplayView::kWaterfall;
        break;
      case DisplayView::kWaterfall:
        next = DisplayView::kAps;
        break;
      case DisplayView::kAps:
        next = DisplayView::kLink;
        break;
      case DisplayView::kLink:
        next = DisplayView::kDistance;
        break;
      case DisplayView::kDistance:
        next = DisplayView::kBle;
        break;
      case DisplayView::kBle:
        next = hw ? DisplayView::kHuntWifi
                  : (hb ? DisplayView::kHuntBle : DisplayView::kPet);
        break;
      case DisplayView::kHuntWifi:
        next = hb ? DisplayView::kHuntBle : DisplayView::kPet;
        break;
      case DisplayView::kHuntBle:
      default:
        next = DisplayView::kPet;
        break;
    }
    active_view_.store(static_cast<uint8_t>(next), std::memory_order_release);
    TouchActivity();
    version_.fetch_add(1, std::memory_order_release);
  }

  void SetLed(bool override_enabled, uint8_t r, uint8_t g, uint8_t b) {
    k_mutex_lock(&mutex_, K_FOREVER);
    led_override_ = override_enabled;
    led_r_ = r;
    led_g_ = g;
    led_b_ = b;
    k_mutex_unlock(&mutex_);
    version_.fetch_add(1, std::memory_order_release);
  }

  void SetDisplayMessage(std::string_view msg) {
    k_mutex_lock(&mutex_, K_FOREVER);
    const size_t n = msg.size() < sizeof(display_message_) - 1
                         ? msg.size()
                         : sizeof(display_message_) - 1;
    std::memcpy(display_message_, msg.data(), n);
    display_message_[n] = '\0';
    k_mutex_unlock(&mutex_);
    TouchActivity();
    version_.fetch_add(1, std::memory_order_release);
  }

  void SetIpv4(std::string_view ip) {
    k_mutex_lock(&mutex_, K_FOREVER);
    const size_t n =
        ip.size() < sizeof(ipv4_) - 1 ? ip.size() : sizeof(ipv4_) - 1;
    std::memcpy(ipv4_, ip.data(), n);
    ipv4_[n] = '\0';
    k_mutex_unlock(&mutex_);
  }

  DeviceSnapshot Snapshot() const {
    DeviceSnapshot snap;
    snap.boot_presses = boot_presses_.load(std::memory_order_relaxed);
    snap.active_view = ActiveView();
    snap.pet_species = GetPetSpecies();
    k_mutex_lock(&mutex_, K_FOREVER);
    snap.led_override = led_override_;
    snap.led_r = led_r_;
    snap.led_g = led_g_;
    snap.led_b = led_b_;
    std::memcpy(snap.display_message, display_message_,
                sizeof(display_message_));
    std::memcpy(snap.ipv4, ipv4_, sizeof(ipv4_));
    std::memcpy(snap.pet_mood, pet_mood_, sizeof(pet_mood_));
    k_mutex_unlock(&mutex_);
    return snap;
  }

 private:
  mutable k_mutex mutex_{};
  std::atomic<bool> hunt_wifi_enabled_{false};
  std::atomic<bool> hunt_ble_enabled_{false};
  std::atomic<uint32_t> boot_presses_{0};
  std::atomic<uint32_t> version_{0};
  std::atomic<uint8_t> active_view_{static_cast<uint8_t>(DisplayView::kPet)};
  std::atomic<uint8_t> pet_species_{static_cast<uint8_t>(PetSpecies::kKitten)};
  std::atomic<uint32_t> last_boop_ms_{0};
  std::atomic<uint32_t> last_activity_ms_{0};
  bool led_override_ = false;
  uint8_t led_r_ = 0;
  uint8_t led_g_ = 0;
  uint8_t led_b_ = 0;
  char display_message_[48] = {};
  char ipv4_[16] = {};
  char pet_mood_[16] = {};
};

}  // namespace tdongle
