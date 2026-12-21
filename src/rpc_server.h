// Pigweed HDLC + RPC server over USB Serial/JTAG or USB CDC-ACM (with HDLC logs).
#pragma once

#include "dongle_state.h"
#include "screen.h"

struct device;

namespace tdongle {

// Starts the HDLC UART listener thread and registers the tdongle.Dongle,
// tdongle.Radio, and tdongle.Storage RPC services. When `uart_dev` is null,
// defaults to the board's chosen zephyr,console UART (USB-Serial/JTAG).
void StartRpcServer(DongleState& state,
                    const Screen& screen,
                    const device* uart_dev = nullptr);

}  // namespace tdongle
