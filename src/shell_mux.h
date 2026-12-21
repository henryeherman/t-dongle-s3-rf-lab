/* Multiplexed interactive Zephyr shell sharing the USB-Serial/JTAG UART with
 * Pigweed HDLC RPC.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Provided by rpc_server.cc (mutex-locked raw write to the USB UART). */
void tdongle_uart_write_raw(const uint8_t *data, size_t len);
void tdongle_schedule_bootrom_reboot(void);
void tdongle_on_mode_changed(bool shell_active);

bool shell_mux_is_active(void);
void shell_mux_enter_shell(void);
void shell_mux_enter_rpc(void);
void shell_mux_push_rx(const uint8_t *data, size_t len);

#ifdef __cplusplus
}
#endif
