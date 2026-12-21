"""Pytest options and fixtures for live T-Dongle S3 Pigweed RPC tests."""

from __future__ import annotations

import pytest

from dongle_client import DEFAULT_BAUD, DongleClient


def pytest_addoption(parser: pytest.Parser) -> None:
    parser.addoption(
        "--port",
        action="store",
        default=None,
        help="T-Dongle S3 serial device (default: auto-detect Espressif USB-JTAG)",
    )
    parser.addoption(
        "--baud",
        action="store",
        type=int,
        default=DEFAULT_BAUD,
        help=f"Serial baud rate (default: {DEFAULT_BAUD})",
    )
    parser.addoption(
        "--run-bootrom",
        action="store_true",
        default=False,
        help="Include RebootToBootloader test (resets the board into ROM bootloader and back).",
    )


@pytest.fixture(scope="module")
def dongle(request: pytest.FixtureRequest):
    port = request.config.getoption("--port")
    baud = request.config.getoption("--baud")
    with DongleClient(port=port, baudrate=baud) as client:
        yield client
        # Leave the board in its default interactive state after tests.
        try:
            client.display_message("")
            client.led_rainbow()
            client.set_view("pet")
        except Exception:
            pass
