// Pigweed HDLC + RPC server over USB Serial/JTAG (with HDLC-framed logs).
#pragma once

#include "dongle_state.h"
#include "screen.h"

namespace tdongle {

// Starts the HDLC UART listener thread and registers the tdongle.Dongle and
// tdongle.Radio RPC services. Must be called once with static state & screen.
void StartRpcServer(DongleState& state, const Screen& screen);

}  // namespace tdongle
