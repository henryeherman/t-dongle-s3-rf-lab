// Read-only RF proximity & distance estimator (fixed-point integer
// log-distance path-loss model with dual-EMA RSSI smoothing, trend detection,
// and Wi-Fi / BLE targeting).
#pragma once

#include <cstdint>
#include <string_view>

#include "wifi_analyzer.h"

namespace tdongle {

enum class DistanceTargetKind : uint8_t {
  kAuto = 0,  // Connected Wi-Fi AP if associated, else strongest visible AP
  kWifi = 1,  // Wi-Fi AP matching target filter (or strongest AP if empty)
  kBle = 2,   // BLE device matching target filter (or strongest BLE if empty)
};

enum class DistanceEnv : uint8_t {
  kIndoor = 0,  // n = 2.7 (typical home / office)
  kOpen = 1,    // n = 2.0 (free space / line of sight)
  kDense = 2,   // n = 3.5 (heavy walls / cluttered indoor)
};

enum class DistanceZone : uint8_t {
  kUnknown = 0,
  kImmediate = 1,  // < 1.5 m
  kNear = 2,       // 1.5 - 5.0 m
  kMid = 3,        // 5.0 - 15.0 m
  kFar = 4,        // > 15.0 m
};

enum class DistanceTrend : uint8_t {
  kSteady = 0,
  kCloser = 1,
  kFarther = 2,
};

struct DistanceConfig {
  DistanceTargetKind kind = DistanceTargetKind::kAuto;
  DistanceEnv env = DistanceEnv::kIndoor;
  // Optional 1 m reference power in dBm; 0 uses default (-40 Wi-Fi, -59 BLE).
  int8_t tx_power_1m_dbm = 0;
  // Single target or comma-separated multi-target list (e.g. "iBeacon 5:88,CELL-").
  char target[128] = {};
};

struct DistanceSnapshot {
  bool valid = false;
  bool is_ble = false;
  char target_label[33] = {};
  char target_addr[18] = {};
  int8_t rssi_raw = -100;
  int16_t rssi_ema_x10 = -1000;  // Tenths of dBm (e.g. -645 = -64.5 dBm)
  uint16_t distance_cm = 0;      // Centimeters (e.g. 420 = 4.20 m)
  uint16_t min_distance_cm = 0;
  uint16_t max_distance_cm = 0;
  int8_t tx_power_1m_dbm = -40;
  uint8_t path_loss_n_x10 = 27;  // Tenths (20 = 2.0, 27 = 2.7, 35 = 3.5)
  DistanceEnv env = DistanceEnv::kIndoor;
  DistanceTargetKind config_kind = DistanceTargetKind::kAuto;
  DistanceZone zone = DistanceZone::kUnknown;
  DistanceTrend trend = DistanceTrend::kSteady;
  uint32_t samples = 0;
  // Multi-node Cell/Mesh handoff stats (how many visible nodes match the
  // target filter, how many times the strongest matching node changed, and
  // the uptime ms of the most recent handoff).
  uint8_t matched_count = 0;
  uint16_t handoff_count = 0;
  uint32_t last_handoff_ms = 0;
};

const char* DistanceEnvName(DistanceEnv env);
const char* DistanceZoneName(DistanceZone zone);
const char* DistanceTrendName(DistanceTrend trend);
uint8_t DistancePathLossNx10(DistanceEnv env);

void SetDistanceConfig(DistanceTargetKind kind,
                       DistanceEnv env,
                       int8_t tx_power_1m_dbm,
                       std::string_view target);
DistanceConfig GetDistanceConfig();

// Temporarily overrides the active distance target (e.g. while in SD-backed
// Hunt Wi-Fi or Hunt BLE mode) without clobbering the user's saved Distance
// mode configuration.
void SetDistanceHuntOverride(bool active, const DistanceConfig& hunt_cfg);

// Feeds the latest link / cached RF scan data into the estimator.
void UpdateDistanceEstimator(const LinkQualityData& link);

DistanceSnapshot GetDistanceSnapshot();

}  // namespace tdongle
