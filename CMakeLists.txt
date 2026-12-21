cmake_minimum_required(VERSION 3.20)

# Default to the T-Dongle S3 application core so a bare `west build app` works.
set(BOARD tdongle_s3/esp32s3/procpu CACHE STRING "")

# Collect all generated Python protos in one directory so Pigweed's protoc
# plugins (and our host console/tests) can import them cleanly.
set(pw_protobuf_compiler_PYTHON_OUT_DIR "${CMAKE_BINARY_DIR}/pw_python_protos" CACHE PATH "")

find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})
project(t_dongle LANGUAGES C CXX)

include(${ZEPHYR_PIGWEED_MODULE_DIR}/pw_protobuf_compiler/proto.cmake)

pw_proto_library(dongle_protos
  STRIP_PREFIX
    ${CMAKE_CURRENT_SOURCE_DIR}/proto
  PREFIX
    tdongle
  SOURCES
    proto/dongle.proto
  INPUTS
    proto/dongle.options
)

target_include_directories(app PRIVATE
  ${ZEPHYR_BASE}/subsys/net/l2
)

target_sources(app PRIVATE
  src/ble_scanner.cc
  src/distance_estimator.cc
  src/main.cc
  src/ota_updater.cc
  src/pet_view.cc
  src/rpc_server.cc
  src/screen.cc
  src/sd_storage.cc
  src/shell_mux.c
  src/usb_drive.cc
  src/usb_drive_desc.c
  src/wifi_analyzer.cc
)

# Kconfig builds these Pigweed libraries; the app links what it uses.
target_link_libraries(app PRIVATE
  dongle_protos.nanopb_rpc
  pw_chrono.system_clock
  pw_hdlc
  pw_hdlc.default_addresses
  pw_hdlc.rpc_channel_output
  pw_log
  pw_rpc.server
  pw_status
  pw_stream
  pw_string
  pw_thread.sleep
)
