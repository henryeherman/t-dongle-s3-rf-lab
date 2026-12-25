/**
 * T-Dongle S3 Web Serial Client (ChromeOS / Chrome / Edge)
 *
 * Pure zero-dependency ES module supporting BOTH firmware modes over Web Serial:
 *   1. Hardware SDR Mode: 96-byte CRC16-CCITT verified "SDR1" binary spectrum stream
 *   2. RF Lab Mode:       Pigweed HDLC + protobuf RPC (Status, LCD Mirror, Pet, Wi-Fi, BLE, Distance, Mode Swap)
 *
 * Licensed under Apache-2.0.
 */

const HDLC_FLAG = 0x7e;
const HDLC_ESC = 0x7d;
const HDLC_ESC_XOR = 0x20;
const HDLC_ADDR_LOG = 0x01;
const HDLC_ADDR_RPC = 0x52; // 'R'
const HDLC_CTRL_UI = 0x03;

// IEEE 802.3 CRC-32 table (matching Pigweed pw_hdlc)
const CRC32_TABLE = (() => {
  const tbl = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    tbl[i] = c >>> 0;
  }
  return tbl;
})();

export function crc32(bytes) {
  let c = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    c = CRC32_TABLE[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

export function crc16Ccitt(bytes, len = bytes.length) {
  let crc = 0xffff;
  for (let i = 0; i < len; i++) {
    crc ^= bytes[i] << 8;
    for (let b = 0; b < 8; b++) {
      crc = (crc & 0x8000) ? (((crc << 1) ^ 0x1021) & 0xffff) : ((crc << 1) & 0xffff);
    }
  }
  return crc;
}

// Pigweed pw_rpc 32-bit string hash (HASH_CONSTANT = 65599)
export function hash65599(str) {
  let hash = str.length >>> 0;
  let coeff = 65599;
  for (let i = 0; i < str.length; i++) {
    hash = (hash + Math.imul(coeff, str.charCodeAt(i))) >>> 0;
    coeff = Math.imul(coeff, 65599) >>> 0;
  }
  return hash >>> 0;
}

const CHANNEL_ID = 1;
const SVC = {
  DONGLE: hash65599("tdongle.Dongle"),
  RADIO: hash65599("tdongle.Radio"),
  STORAGE: hash65599("tdongle.Storage"),
};
const METH = {
  GET_STATUS: hash65599("GetStatus"),
  SET_LED: hash65599("SetLed"),
  DISPLAY_MESSAGE: hash65599("DisplayMessage"),
  SET_VIEW: hash65599("SetView"),
  SET_PET: hash65599("SetPet"),
  EXEC_SHELL: hash65599("ExecShell"),
  CAPTURE_SCREEN: hash65599("CaptureScreen"),
  SCAN_WIFI: hash65599("ScanWifi"),
  GET_CHANNEL_REPORT: hash65599("GetChannelReport"),
  GET_LINK_QUALITY: hash65599("GetLinkQuality"),
  SCAN_LAN: hash65599("ScanLan"),
  SCAN_BLE: hash65599("ScanBle"),
  SET_DISTANCE_CONFIG: hash65599("SetDistanceConfig"),
  GET_DISTANCE_ESTIMATE: hash65599("GetDistanceEstimate"),
  STORAGE_GET_INFO: hash65599("GetInfo"),
  STORAGE_SET_LOGGING: hash65599("SetLogging"),
  STORAGE_SAVE_SCREENSHOT: hash65599("SaveScreenshot"),
  STORAGE_SAVE_CONFIG: hash65599("SaveConfig"),
  STORAGE_WRITE_FILE_CHUNK: hash65599("WriteFileChunk"),
  STORAGE_DELETE_FILE: hash65599("DeleteFile"),
  STORAGE_FORMAT_SD: hash65599("FormatSd"),
  STORAGE_ENTER_USB_DRIVE_MODE: hash65599("EnterUsbDriveMode"),
  STORAGE_EXIT_USB_DRIVE_MODE: hash65599("ExitUsbDriveMode"),
  APPLY_SD_UPDATE: hash65599("ApplySdUpdate"),
};

const PKT_TYPE = {
  REQUEST: 0,
  RESPONSE: 1,
  CLIENT_ERROR: 4,
  SERVER_ERROR: 5,
  SERVER_STREAM: 7,
};

// ---------------------------------------------------------------------------
// Minimal Protobuf Wire Encoder / Decoder (varint, fixed32, length-delimited)
// ---------------------------------------------------------------------------
const textEnc = new TextEncoder();
const textDec = new TextDecoder("utf-8", { fatal: false });

class PbWriter {
  constructor() { this.buf = []; }
  varint(v) {
    let n = BigInt(v);
    if (n < 0n) n = BigInt.asUintN(64, n);
    while (n >= 0x80n) {
      this.buf.push(Number((n & 0x7fn) | 0x80n));
      n >>= 7n;
    }
    this.buf.push(Number(n));
  }
  tag(field, wire) { this.varint((field << 3) | wire); }
  uint32(field, v) { if (v) { this.tag(field, 0); this.varint(v >>> 0); } }
  int32(field, v) { if (v) { this.tag(field, 0); this.varint(v | 0); } }
  bool(field, v) { if (v) { this.tag(field, 0); this.buf.push(1); } }
  fixed32(field, v) {
    this.tag(field, 5);
    this.buf.push(v & 0xff, (v >>> 8) & 0xff, (v >>> 16) & 0xff, (v >>> 24) & 0xff);
  }
  bytes(field, u8) {
    if (!u8 || u8.length === 0) return;
    this.tag(field, 2);
    this.varint(u8.length);
    for (let i = 0; i < u8.length; i++) this.buf.push(u8[i]);
  }
  string(field, s) {
    if (!s) return;
    this.bytes(field, textEnc.encode(s));
  }
  finish() { return new Uint8Array(this.buf); }
}

function pbDecodeFields(u8) {
  const fields = [];
  let pos = 0;
  const readVarint = () => {
    let res = 0n, shift = 0n;
    while (pos < u8.length) {
      const b = u8[pos++];
      res |= BigInt(b & 0x7f) << shift;
      if ((b & 0x80) === 0) break;
      shift += 7n;
    }
    return res;
  };
  while (pos < u8.length) {
    const key = Number(readVarint());
    const field = key >>> 3;
    const wire = key & 7;
    if (wire === 0) {
      fields.push({ field, wire, val: readVarint() });
    } else if (wire === 5) {
      const v = (u8[pos] | (u8[pos + 1] << 8) | (u8[pos + 2] << 16) | (u8[pos + 3] << 24)) >>> 0;
      pos += 4;
      fields.push({ field, wire, val: v });
    } else if (wire === 2) {
      const len = Number(readVarint());
      const slice = u8.subarray(pos, pos + len);
      pos += len;
      fields.push({ field, wire, val: slice });
    } else if (wire === 1) {
      pos += 8;
    } else {
      break;
    }
  }
  return fields;
}

const toI32 = (bi) => Number(BigInt.asIntN(32, bi));
const toU32 = (bi) => Number(BigInt.asUintN(32, bi));

// ---------------------------------------------------------------------------
// HDLC Frame Encode / Decode
// ---------------------------------------------------------------------------
function encodeHdlcAddress(addr) {
  // Pigweed HDLC 1-byte address format: (addr << 1) | 1
  return new Uint8Array([((addr & 0x7f) << 1) | 1]);
}

function encodeHdlcFrame(addr, payload) {
  const addrBytes = encodeHdlcAddress(addr);
  const raw = new Uint8Array(addrBytes.length + 1 + payload.length);
  raw.set(addrBytes, 0);
  raw[addrBytes.length] = HDLC_CTRL_UI;
  raw.set(payload, addrBytes.length + 1);
  const fcs = crc32(raw);

  const out = [HDLC_FLAG];
  const pushEsc = (b) => {
    if (b === HDLC_FLAG || b === HDLC_ESC) {
      out.push(HDLC_ESC, b ^ HDLC_ESC_XOR);
    } else {
      out.push(b);
    }
  };
  for (let i = 0; i < raw.length; i++) pushEsc(raw[i]);
  pushEsc(fcs & 0xff);
  pushEsc((fcs >>> 8) & 0xff);
  pushEsc((fcs >>> 16) & 0xff);
  pushEsc((fcs >>> 24) & 0xff);
  out.push(HDLC_FLAG);
  return new Uint8Array(out);
}

class HdlcDecoder {
  constructor() {
    this.buf = [];
    this.esc = false;
  }
  push(chunk, onFrame) {
    for (let i = 0; i < chunk.length; i++) {
      const b = chunk[i];
      if (b === HDLC_FLAG) {
        if (this.buf.length >= 6) {
          const raw = new Uint8Array(this.buf);
          const dataLen = raw.length - 4;
          const gotCrc = (raw[dataLen] | (raw[dataLen + 1] << 8) | (raw[dataLen + 2] << 16) | (raw[dataLen + 3] << 24)) >>> 0;
          if (crc32(raw.subarray(0, dataLen)) === gotCrc) {
            // Decode 1-byte Pigweed HDLC address
            let idx = 0;
            let addr = 0;
            while (idx < dataLen) {
              const ab = raw[idx++];
              addr = (addr << 7) | (ab >>> 1);
              if (ab & 1) break;
            }
            if (idx < dataLen) {
              idx++; // skip control byte
              onFrame(addr, raw.subarray(idx, dataLen));
            }
          }
        }
        this.buf.length = 0;
        this.esc = false;
      } else if (this.esc) {
        this.buf.push(b ^ HDLC_ESC_XOR);
        this.esc = false;
      } else if (b === HDLC_ESC) {
        this.esc = true;
      } else {
        if (this.buf.length < 4096) this.buf.push(b);
      }
    }
  }
}

// ---------------------------------------------------------------------------
// Message Decoders
// ---------------------------------------------------------------------------
function decodeRpcPacket(u8) {
  const p = { type: 0, channelId: 0, serviceId: 0, methodId: 0, payload: new Uint8Array(0), status: 0, callId: 0 };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) p.type = toI32(f.val);
    else if (f.field === 2) p.channelId = toU32(f.val);
    else if (f.field === 3) p.serviceId = f.val;
    else if (f.field === 4) p.methodId = f.val;
    else if (f.field === 5) p.payload = f.val;
    else if (f.field === 6) p.status = toU32(f.val);
    else if (f.field === 7) p.callId = toU32(f.val);
  }
  return p;
}

function decodeStatus(u8) {
  const s = {
    uptimeMs: 0, bootPresses: 0, ipv4: "", ledOverride: false, ledR: 0, ledG: 0, ledB: 0,
    displayMessage: "", activeView: 0, petSpecies: 0, petMood: "", sdMounted: false, sdLogging: false, usbDriveMode: false,
  };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) s.uptimeMs = Number(f.val);
    else if (f.field === 2) s.bootPresses = toU32(f.val);
    else if (f.field === 3) s.ipv4 = textDec.decode(f.val);
    else if (f.field === 4) s.ledOverride = f.val !== 0n;
    else if (f.field === 5) s.ledR = toU32(f.val);
    else if (f.field === 6) s.ledG = toU32(f.val);
    else if (f.field === 7) s.ledB = toU32(f.val);
    else if (f.field === 8) s.displayMessage = textDec.decode(f.val);
    else if (f.field === 9) s.activeView = toI32(f.val);
    else if (f.field === 10) s.petSpecies = toI32(f.val);
    else if (f.field === 11) s.petMood = textDec.decode(f.val);
    else if (f.field === 12) s.sdMounted = f.val !== 0n;
    else if (f.field === 13) s.sdLogging = f.val !== 0n;
    else if (f.field === 14) s.usbDriveMode = f.val !== 0n;
  }
  return s;
}

function decodeScreenChunk(u8) {
  const c = { width: 160, height: 80, yOffset: 0, rows: 0, rgb565Be: new Uint8Array(0) };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) c.width = toU32(f.val);
    else if (f.field === 2) c.height = toU32(f.val);
    else if (f.field === 3) c.yOffset = toU32(f.val);
    else if (f.field === 4) c.rows = toU32(f.val);
    else if (f.field === 5) c.rgb565Be = f.val;
  }
  return c;
}

function decodeChannelReport(u8) {
  const rep = { channels: [], bestChannel: 1, totalAps: 0, nonStandardAps: 0 };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) {
      const ch = { channel: 0, apCount: 0, overlappingAps: 0, maxRssi: -100, overlapScore: 0 };
      for (const cf of pbDecodeFields(f.val)) {
        if (cf.field === 1) ch.channel = toU32(cf.val);
        else if (cf.field === 2) ch.apCount = toU32(cf.val);
        else if (cf.field === 3) ch.overlappingAps = toU32(cf.val);
        else if (cf.field === 4) ch.maxRssi = toI32(cf.val);
        else if (cf.field === 5) ch.overlapScore = toU32(cf.val);
      }
      rep.channels.push(ch);
    } else if (f.field === 2) rep.bestChannel = toU32(f.val);
    else if (f.field === 3) rep.totalAps = toU32(f.val);
    else if (f.field === 4) rep.nonStandardAps = toU32(f.val);
  }
  return rep;
}

function decodeApInfo(u8) {
  const a = { ssid: "", bssid: "", channel: 0, rssi: -100, security: "" };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) a.ssid = textDec.decode(f.val);
    else if (f.field === 2) a.bssid = textDec.decode(f.val);
    else if (f.field === 3) a.channel = toU32(f.val);
    else if (f.field === 4) a.rssi = toI32(f.val);
    else if (f.field === 5) a.security = textDec.decode(f.val);
  }
  return a;
}

function decodeBleDevice(u8) {
  const d = { addr: "", name: "", vendor: "", rssi: -100, packets: 0 };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) d.addr = textDec.decode(f.val);
    else if (f.field === 3) d.name = textDec.decode(f.val);
    else if (f.field === 4) d.vendor = textDec.decode(f.val);
    else if (f.field === 7) d.rssi = toI32(f.val);
    else if (f.field === 8) d.packets = toU32(f.val);
  }
  return d;
}

function decodeDistance(u8) {
  const d = {
    valid: false, isBle: false, targetLabel: "", targetAddr: "",
    rssiRaw: -100, rssiEmaX10: -1000, distanceCm: 0, minDistanceCm: 0, maxDistanceCm: 0,
    txPower1mDbm: -40, pathLossNX10: 27, env: "indoor", zone: "", trend: "", samples: 0,
  };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) d.valid = f.val !== 0n;
    else if (f.field === 2) d.isBle = f.val !== 0n;
    else if (f.field === 3) d.targetLabel = textDec.decode(f.val);
    else if (f.field === 4) d.targetAddr = textDec.decode(f.val);
    else if (f.field === 5) d.rssiRaw = toI32(f.val);
    else if (f.field === 6) d.rssiEmaX10 = toI32(f.val);
    else if (f.field === 7) d.distanceCm = toU32(f.val);
    else if (f.field === 8) d.minDistanceCm = toU32(f.val);
    else if (f.field === 9) d.maxDistanceCm = toU32(f.val);
    else if (f.field === 10) d.txPower1mDbm = toI32(f.val);
    else if (f.field === 11) d.pathLossNX10 = toU32(f.val);
    else if (f.field === 12) d.env = textDec.decode(f.val);
    else if (f.field === 13) d.zone = textDec.decode(f.val);
    else if (f.field === 14) d.trend = textDec.decode(f.val);
    else if (f.field === 15) d.samples = toU32(f.val);
  }
  return d;
}

function decodeLinkQuality(u8) {
  const l = {
    connected: false, ssid: "", bssid: "", channel: 0, rssi: -100, linkMode: "",
    security: "", ipv4: "", netmask: "", gateway: "", gatewayRttMs: -1, lanHostsKnown: 0,
  };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) l.connected = f.val !== 0n;
    else if (f.field === 2) l.ssid = textDec.decode(f.val);
    else if (f.field === 3) l.bssid = textDec.decode(f.val);
    else if (f.field === 4) l.channel = toU32(f.val);
    else if (f.field === 5) l.rssi = toI32(f.val);
    else if (f.field === 6) l.linkMode = textDec.decode(f.val);
    else if (f.field === 7) l.security = textDec.decode(f.val);
    else if (f.field === 8) l.ipv4 = textDec.decode(f.val);
    else if (f.field === 9) l.netmask = textDec.decode(f.val);
    else if (f.field === 10) l.gateway = textDec.decode(f.val);
    else if (f.field === 11) l.gatewayRttMs = toI32(f.val);
    else if (f.field === 12) l.lanHostsKnown = toU32(f.val);
  }
  return l;
}

function decodeLanHost(u8) {
  const h = { ip: "", mac: "", isGateway: false, icmpReply: false, rttMs: -1 };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) h.ip = textDec.decode(f.val);
    else if (f.field === 2) h.mac = textDec.decode(f.val);
    else if (f.field === 3) h.isGateway = f.val !== 0n;
    else if (f.field === 4) h.icmpReply = f.val !== 0n;
    else if (f.field === 5) h.rttMs = toI32(f.val);
  }
  return h;
}

function decodeExecShell(u8) {
  const r = { exitCode: 0, output: "", truncated: false };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) r.exitCode = toI32(f.val);
    else if (f.field === 2) r.output = textDec.decode(f.val);
    else if (f.field === 3) r.truncated = f.val !== 0n;
  }
  return r;
}

function decodeStorageInfo(u8) {
  const s = {
    mounted: false, totalMb: 0, freeMb: 0, loggingEnabled: false, logIntervalS: 15,
    activeLogFile: "", logEntries: 0, screenshotsSaved: 0, lastError: "", usbDriveMode: false,
  };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) s.mounted = f.val !== 0n;
    else if (f.field === 2) s.totalMb = toU32(f.val);
    else if (f.field === 3) s.freeMb = toU32(f.val);
    else if (f.field === 4) s.loggingEnabled = f.val !== 0n;
    else if (f.field === 5) s.logIntervalS = toU32(f.val);
    else if (f.field === 6) s.activeLogFile = textDec.decode(f.val);
    else if (f.field === 7) s.logEntries = toU32(f.val);
    else if (f.field === 8) s.screenshotsSaved = toU32(f.val);
    else if (f.field === 9) s.lastError = textDec.decode(f.val);
    else if (f.field === 10) s.usbDriveMode = f.val !== 0n;
  }
  return s;
}

function decodeSdAction(u8) {
  const r = { ok: false, message: "" };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) r.ok = f.val !== 0n;
    else if (f.field === 2) r.message = textDec.decode(f.val);
  }
  return r;
}

function decodeScreenshot(u8) {
  const r = { ok: false, path: "", sizeBytes: 0, error: "" };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) r.ok = f.val !== 0n;
    else if (f.field === 2) r.path = textDec.decode(f.val);
    else if (f.field === 3) r.sizeBytes = toU32(f.val);
    else if (f.field === 4) r.error = textDec.decode(f.val);
  }
  return r;
}

function decodeOtaResponse(u8) {
  const r = { ok: false, bytesWritten: 0, message: "" };
  for (const f of pbDecodeFields(u8)) {
    if (f.field === 1) r.ok = f.val !== 0n;
    else if (f.field === 2) r.bytesWritten = toU32(f.val);
    else if (f.field === 3) r.message = textDec.decode(f.val);
  }
  return r;
}

// ---------------------------------------------------------------------------
// Main TDongleWebSerial Client
// ---------------------------------------------------------------------------
export class TDongleWebSerial {
  constructor({ onLog, onSdrFrame, onDisconnect } = {}) {
    this.onLog = onLog || (() => {});
    this.onSdrFrame = onSdrFrame || (() => {});
    this.onDisconnect = onDisconnect || (() => {});

    this.port = null;
    this.reader = null;
    this.writer = null;
    this.mode = null; // "sdr" | "rflab"
    this.running = false;
    this.nextCallId = 1;
    this.pending = new Map(); // key = `${svc}:${meth}:${callId}`
    this._rpcChain = Promise.resolve();
    this.hdlc = new HdlcDecoder();
    this.sdrBuf = [];
    this.rawProbeBuf = [];
    this.probingSdr = false;
  }

  static isSupported() {
    return typeof navigator !== "undefined" && "serial" in navigator;
  }

  async connect({ anyPort = false } = {}) {
    if (!TDongleWebSerial.isSupported()) {
      throw new Error("Web Serial API is not supported in this browser. Use Chrome, ChromeOS, or Edge.");
    }
    const opts = anyPort ? {} : { filters: [{ usbVendorId: 0x303a }, { usbVendorId: 0x2fe3 }] };
    this.port = await navigator.serial.requestPort(opts);

    try {
      // Only open if not already open (e.g. after a firmware reboot where Chrome
      // kept the SerialPort handle open).
      if (!this.port.readable || !this.port.writable) {
        try {
          await this.port.open({ baudRate: 115200 });
        } catch (err) {
          if (!String(err).includes("already open")) throw err;
        }
      }
      if (this.port.readable?.locked || this.port.writable?.locked) {
        throw new Error(
          "Serial port is still locked by an earlier session. Close other Studio tabs or reload this tab and try again."
        );
      }

      // Assert DTR=true, RTS=false so ESP32-S3 USB-Serial/JTAG (303a:1001) flushes TX
      // and never stays in reset/paused state on Linux/ChromeOS.
      try {
        await this.port.setSignals({ dataTerminalReady: true, requestToSend: false });
      } catch (_) {}

      this.writer = this.port.writable.getWriter();
      this.reader = this.port.readable.getReader();
      this.running = true;
      this.sdrBuf = [];
      this.rawProbeBuf = [];
      this.probingSdr = true;

      this._readLoopPromise = this._readLoop();

      // 1. Probe SDR Mode first (harmless 'qp' ping — ignored by RF Lab HDLC).
      // Retry once after 450 ms in case a 160-bin sweep was mid-flight when 'qp' arrived.
      await new Promise((r) => setTimeout(r, 40));
      await this._writeWithTimeout(textEnc.encode("qp"), 1500);
      let sdrVer = await this._waitForSdrPing(450);
      if (sdrVer === 0) {
        await this._writeWithTimeout(textEnc.encode("qp"), 1500);
        sdrVer = await this._waitForSdrPing(450);
      }
      this.probingSdr = false;

      if (sdrVer > 0) {
        this.mode = "sdr";
        this.sdrBuf = [];
        // Request high-res SDR2 (160-bin 0.25 dB) if supported, else legacy SDR1.
        await this._writeWithTimeout(textEnc.encode(sdrVer >= 2 ? "B" : "b"), 1500);
        return { mode: "sdr", version: sdrVer };
      }

      // 2. Otherwise verify RF Lab Mode (Pigweed HDLC RPC)
      this.mode = "rflab";
      const status = await this.getStatus();
      return { mode: "rflab", status };
    } catch (err) {
      await this.disconnect();
      throw err;
    }
  }

  async _writeWithTimeout(u8, ms = 1500) {
    let timer;
    try {
      await Promise.race([
        this.writeRaw(u8),
        new Promise((_, reject) => {
          timer = setTimeout(() => reject(new Error("Serial write timeout — check USB cable or reload tab")), ms);
        }),
      ]);
    } finally {
      clearTimeout(timer);
    }
  }

  async _waitForSdrPing(ms) {
    const deadline = performance.now() + ms;
    while (performance.now() < deadline) {
      if (this.rawProbeBuf.length > 0) {
        // Check raw binary magic first ("SDR2" / "SDR1") in case stream is already active
        const b = this.rawProbeBuf;
        for (let i = 0; i <= b.length - 4; i++) {
          if (b[i] === 0x53 && b[i + 1] === 0x44 && b[i + 2] === 0x52) {
            if (b[i + 3] === 0x32) return 2;
            if (b[i + 3] === 0x31) return 1;
          }
        }
        const txt = textDec.decode(new Uint8Array(b));
        if (txt.includes("T-DONGLE-SDR2")) return 2;
        if (txt.includes("T-DONGLE-SDR")) return 1;
      }
      await new Promise((r) => setTimeout(r, 30));
    }
    return 0;
  }

  async disconnect() {
    this.running = false;
    this.probingSdr = false;
    try {
      if (this.mode === "sdr" && this.writer) {
        await this._writeWithTimeout(textEnc.encode("q"), 300);
      }
    } catch (_) {}
    try { if (this.reader) await this.reader.cancel(); } catch (_) {}
    if (this._readLoopPromise) {
      try {
        await Promise.race([
          this._readLoopPromise,
          new Promise((r) => setTimeout(r, 400)),
        ]);
      } catch (_) {}
      this._readLoopPromise = null;
    }
    try { if (this.reader) this.reader.releaseLock(); } catch (_) {}
    try { if (this.writer) this.writer.releaseLock(); } catch (_) {}
    try { if (this.port) await this.port.close(); } catch (_) {}
    this.reader = null;
    this.writer = null;
    this.port = null;
    this.mode = null;
    for (const [, p] of this.pending) p.reject(new Error("Disconnected"));
    this.pending.clear();
  }

  async writeRaw(u8) {
    if (!this.writer) throw new Error("Serial port not open");
    await this.writer.write(u8);
  }

  async _readLoop() {
    try {
      while (this.running && this.reader) {
        const { value, done } = await this.reader.read();
        if (done) break;
        if (!value || value.length === 0) continue;

        if (this.probingSdr) {
          for (let i = 0; i < value.length; i++) this.rawProbeBuf.push(value[i]);
          continue;
        }
        if (this.mode === "sdr") {
          this._consumeSdrBytes(value);
        } else {
          this.hdlc.push(value, (addr, payload) => this._handleHdlcFrame(addr, payload));
        }
      }
    } catch (err) {
      if (this.running) this.onLog(`Serial error: ${err.message || err}`);
    } finally {
      const wasRunning = this.running;
      this.running = false;
      if (wasRunning) this.onDisconnect();
    }
  }

  _consumeSdrBytes(chunk) {
    for (let i = 0; i < chunk.length; i++) this.sdrBuf.push(chunk[i]);
    while (this.sdrBuf.length >= 26) {
      // Sync to either "SDR2" (high-res) or "SDR1" (legacy 80-bin)
      let idx = -1;
      let ver = 0;
      for (let i = 0; i <= this.sdrBuf.length - 4; i++) {
        if (this.sdrBuf[i] === 0x53 && this.sdrBuf[i + 1] === 0x44 && this.sdrBuf[i + 2] === 0x52) {
          if (this.sdrBuf[i + 3] === 0x32) { idx = i; ver = 2; break; }
          if (this.sdrBuf[i + 3] === 0x31) { idx = i; ver = 1; break; }
        }
      }
      if (idx < 0) {
        this.sdrBuf.splice(0, Math.max(0, this.sdrBuf.length - 3));
        break;
      }
      if (idx > 0) this.sdrBuf.splice(0, idx);

      if (ver === 2) {
        if (this.sdrBuf.length < 26) break;
        const numBins = this.sdrBuf[12] | (this.sdrBuf[13] << 8);
        if (numBins === 0 || numBins > 1024) {
          this.sdrBuf.splice(0, 1);
          continue;
        }
        const pktLen = 24 + numBins + 2;
        if (this.sdrBuf.length < pktLen) break;
        const pkt = new Uint8Array(this.sdrBuf.slice(0, pktLen));
        const crcWant = pkt[24 + numBins] | (pkt[24 + numBins + 1] << 8);
        if (crc16Ccitt(pkt, 24 + numBins) !== crcWant) {
          this.sdrBuf.splice(0, 1);
          continue;
        }
        this.sdrBuf.splice(0, pktLen);

        const dv = new DataView(pkt.buffer, pkt.byteOffset, pkt.byteLength);
        const startKhz = dv.getUint32(4, true);
        const stepKhz = dv.getUint32(8, true);
        const rxGain = pkt[14];
        const flags = pkt[15];
        const lcdMode = flags & 0x03;
        const rbwMode = (flags >> 2) & 0x03;
        const seq = dv.getUint32(16, true);
        const floorDbm = dv.getInt16(20, true) / 4.0;
        const peakDbm = dv.getInt16(22, true) / 4.0;
        const bins = new Float32Array(numBins);
        for (let i = 0; i < numBins; i++) bins[i] = -100.0 + pkt[24 + i] * 0.25;
        this.onSdrFrame({
          version: 2, startKhz, stepKhz, startMhz: startKhz / 1000.0, numBins,
          rxGain, lcdMode, rbwMode, seq, floorDbm, peakDbm, bins,
        });
      } else {
        if (this.sdrBuf.length < 96) break;
        const pkt = new Uint8Array(this.sdrBuf.slice(0, 96));
        const crcWant = pkt[94] | (pkt[95] << 8);
        if (crc16Ccitt(pkt, 94) !== crcWant) {
          this.sdrBuf.splice(0, 1);
          continue;
        }
        this.sdrBuf.splice(0, 96);

        const startMhz = pkt[4] | (pkt[5] << 8);
        const numBins = Math.min(80, pkt[6] || 80);
        const rxGain = pkt[7];
        const seq = (pkt[8] | (pkt[9] << 8) | (pkt[10] << 16) | (pkt[11] << 24)) >>> 0;
        const bins = new Float32Array(numBins);
        for (let i = 0; i < numBins; i++) {
          const u = pkt[12 + i];
          bins[i] = u >= 128 ? u - 256 : u;
        }
        const lcdMode = pkt[92];
        const peakDbm = pkt[93] >= 128 ? pkt[93] - 256 : pkt[93];
        this.onSdrFrame({
          version: 1, startKhz: startMhz * 1000, stepKhz: 1000, startMhz, numBins,
          rxGain, lcdMode, rbwMode: 2, seq, floorDbm: -92, peakDbm, bins,
        });
      }
    }
    if (this.sdrBuf.length > 8192) this.sdrBuf.length = 0;
  }

  _handleHdlcFrame(addr, payload) {
    if (addr === HDLC_ADDR_LOG) {
      const line = textDec.decode(payload).trim();
      if (line) this.onLog(line);
      return;
    }
    if (addr !== HDLC_ADDR_RPC) return;

    const pkt = decodeRpcPacket(payload);
    // Match by callId or fallback to service:method
    let key = `${pkt.serviceId}:${pkt.methodId}:${pkt.callId}`;
    let entry = this.pending.get(key);
    if (!entry) {
      for (const [k, v] of this.pending.entries()) {
        if (k.startsWith(`${pkt.serviceId}:${pkt.methodId}:`)) {
          key = k;
          entry = v;
          break;
        }
      }
    }
    if (!entry) return;

    if (pkt.type === PKT_TYPE.SERVER_STREAM) {
      entry.chunks.push(pkt.payload);
    } else if (pkt.type === PKT_TYPE.RESPONSE) {
      clearTimeout(entry.timer);
      this.pending.delete(key);
      if (pkt.status !== 0) {
        entry.reject(new Error(`RPC status ${pkt.status}`));
      } else if (entry.streaming) {
        entry.resolve(entry.chunks);
      } else {
        entry.resolve(pkt.payload);
      }
    } else if (pkt.type === PKT_TYPE.SERVER_ERROR) {
      clearTimeout(entry.timer);
      this.pending.delete(key);
      entry.reject(new Error(`RPC server error ${pkt.status}`));
    }
  }

  _rpcCall(serviceId, methodId, payload = new Uint8Array(0), { streaming = false, timeoutMs = 4000 } = {}) {
    // Serialize RPCs so background polling never overlaps user actions on the
    // single-threaded ESP32-S3 Pigweed RPC server or Web Serial WritableStream.
    const run = () => {
      if (!this.running || !this.writer) {
        return Promise.reject(new Error("Serial port not open"));
      }
      const callId = this.nextCallId++;
      const w = new PbWriter();
      w.int32(1, PKT_TYPE.REQUEST);
      w.uint32(2, CHANNEL_ID);
      w.fixed32(3, serviceId);
      w.fixed32(4, methodId);
      w.bytes(5, payload);
      w.uint32(7, callId);
      const frame = encodeHdlcFrame(HDLC_ADDR_RPC, w.finish());

      const key = `${serviceId}:${methodId}:${callId}`;
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          this.pending.delete(key);
          reject(new Error("RPC timeout"));
        }, timeoutMs);
        this.pending.set(key, { resolve, reject, timer, streaming, chunks: [] });
        this.writeRaw(frame).catch((e) => {
          clearTimeout(timer);
          this.pending.delete(key);
          reject(e);
        });
      });
    };
    const next = this._rpcChain.then(run, run);
    this._rpcChain = next.catch(() => {});
    return next;
  }

  // --- SDR Mode Controls ---
  async sdrCommand(ch) { await this.writeRaw(textEnc.encode(ch)); }
  async sdrTune(startKhz, stepKhz) {
    await this.writeRaw(textEnc.encode(`T${Math.round(startKhz)},${Math.round(stepKhz)}\n`));
  }
  async sdrSetRbw(mode) {
    await this.writeRaw(textEnc.encode(`W${Math.max(0, Math.min(2, mode | 0))}`));
  }
  async exitSdrMode() {
    await this.writeRaw(textEnc.encode("q"));
    await new Promise((r) => setTimeout(r, 120));
    await this.writeRaw(textEnc.encode("RFLAB\n"));
    await new Promise((r) => setTimeout(r, 150));
    await this.disconnect();
  }

  // --- RF Lab Mode RPC Wrappers ---
  async getStatus() {
    const raw = await this._rpcCall(SVC.DONGLE, METH.GET_STATUS);
    return decodeStatus(raw);
  }
  async setView(viewId) {
    const w = new PbWriter();
    w.int32(1, viewId);
    await this._rpcCall(SVC.DONGLE, METH.SET_VIEW, w.finish());
  }
  async setPet(species, boop = false) {
    const w = new PbWriter();
    w.int32(1, species);
    w.bool(2, boop);
    await this._rpcCall(SVC.DONGLE, METH.SET_PET, w.finish());
  }
  async setLed(overrideEnabled, r, g, b) {
    const w = new PbWriter();
    w.bool(1, overrideEnabled);
    w.uint32(2, r);
    w.uint32(3, g);
    w.uint32(4, b);
    await this._rpcCall(SVC.DONGLE, METH.SET_LED, w.finish());
  }
  async displayMessage(text) {
    const w = new PbWriter();
    w.string(1, text);
    await this._rpcCall(SVC.DONGLE, METH.DISPLAY_MESSAGE, w.finish());
  }
  async captureScreen() {
    const chunks = await this._rpcCall(SVC.DONGLE, METH.CAPTURE_SCREEN, new Uint8Array(0), { streaming: true, timeoutMs: 5000 });
    const width = 160, height = 80;
    const rgba = new Uint8ClampedArray(width * height * 4);
    for (const raw of chunks) {
      const c = decodeScreenChunk(raw);
      const bytes = c.rgb565Be;
      const pixels = Math.min(c.rows * width, bytes.length >> 1);
      for (let i = 0; i < pixels; i++) {
        const px = (bytes[i * 2] << 8) | bytes[i * 2 + 1];
        const r = ((px >>> 11) & 0x1f) * 255 / 31;
        const g = ((px >>> 5) & 0x3f) * 255 / 63;
        const b = (px & 0x1f) * 255 / 31;
        const dst = (c.yOffset * width + i) * 4;
        rgba[dst] = r; rgba[dst + 1] = g; rgba[dst + 2] = b; rgba[dst + 3] = 255;
      }
    }
    return { width, height, rgba };
  }
  async getChannelReport() {
    const raw = await this._rpcCall(SVC.RADIO, METH.GET_CHANNEL_REPORT, new Uint8Array(0), { timeoutMs: 8000 });
    return decodeChannelReport(raw);
  }
  async scanWifi() {
    const chunks = await this._rpcCall(SVC.RADIO, METH.SCAN_WIFI, new Uint8Array(0), { streaming: true, timeoutMs: 10000 });
    return chunks.map(decodeApInfo);
  }
  async scanBle() {
    const chunks = await this._rpcCall(SVC.RADIO, METH.SCAN_BLE, new Uint8Array(0), { streaming: true, timeoutMs: 10000 });
    return chunks.map(decodeBleDevice);
  }
  async getDistanceEstimate() {
    const raw = await this._rpcCall(SVC.RADIO, METH.GET_DISTANCE_ESTIMATE);
    return decodeDistance(raw);
  }
  async setDistanceConfig({ kind = 0, target = "", env = 0, txPower1m = 0 } = {}) {
    const w = new PbWriter();
    w.int32(1, kind);
    w.string(2, target);
    w.int32(3, env);
    w.int32(4, txPower1m);
    await this._rpcCall(SVC.RADIO, METH.SET_DISTANCE_CONFIG, w.finish());
  }
  async getLinkQuality() {
    const raw = await this._rpcCall(SVC.RADIO, METH.GET_LINK_QUALITY);
    return decodeLinkQuality(raw);
  }
  async scanLan() {
    const chunks = await this._rpcCall(SVC.RADIO, METH.SCAN_LAN, new Uint8Array(0), { streaming: true, timeoutMs: 25000 });
    return chunks.map(decodeLanHost);
  }
  async execShell(command) {
    const w = new PbWriter();
    w.string(1, command);
    const raw = await this._rpcCall(SVC.DONGLE, METH.EXEC_SHELL, w.finish(), { timeoutMs: 8000 });
    return decodeExecShell(raw);
  }
  async getStorageInfo() {
    const raw = await this._rpcCall(SVC.STORAGE, METH.STORAGE_GET_INFO);
    return decodeStorageInfo(raw);
  }
  async sdSetLogging(enabled, intervalS = 0) {
    const w = new PbWriter();
    w.bool(1, enabled);
    w.uint32(2, intervalS);
    const raw = await this._rpcCall(SVC.STORAGE, METH.STORAGE_SET_LOGGING, w.finish());
    return decodeStorageInfo(raw);
  }
  async sdSaveScreenshot() {
    const raw = await this._rpcCall(SVC.STORAGE, METH.STORAGE_SAVE_SCREENSHOT, new Uint8Array(0), { timeoutMs: 8000 });
    return decodeScreenshot(raw);
  }
  async sdSaveConfig() {
    const raw = await this._rpcCall(SVC.STORAGE, METH.STORAGE_SAVE_CONFIG);
    return decodeSdAction(raw);
  }
  async sdWriteFile(path, text) {
    const data = textEnc.encode(text);
    const chunkSize = 256;
    let offset = 0;
    let lastRes = { ok: true, message: "OK" };
    while (offset < data.length || offset === 0) {
      const slice = data.subarray(offset, offset + chunkSize);
      const w = new PbWriter();
      w.string(1, path);
      w.uint32(2, offset);
      w.bytes(3, slice);
      const raw = await this._rpcCall(SVC.STORAGE, METH.STORAGE_WRITE_FILE_CHUNK, w.finish(), { timeoutMs: 8000 });
      lastRes = decodeSdAction(raw);
      if (!lastRes.ok) return lastRes;
      offset += slice.length;
      if (slice.length < chunkSize) break;
      if (offset === data.length) {
        // Exact multiple of 256: send 0-byte EOF marker so firmware closes & reloads.
        const wEof = new PbWriter();
        wEof.string(1, path);
        wEof.uint32(2, offset);
        const rawEof = await this._rpcCall(SVC.STORAGE, METH.STORAGE_WRITE_FILE_CHUNK, wEof.finish(), { timeoutMs: 8000 });
        lastRes = decodeSdAction(rawEof);
        break;
      }
    }
    return lastRes;
  }
  async sdDeleteFile(path) {
    const w = new PbWriter();
    w.string(1, path);
    const raw = await this._rpcCall(SVC.STORAGE, METH.STORAGE_DELETE_FILE, w.finish(), { timeoutMs: 8000 });
    return decodeSdAction(raw);
  }
  async sdFormat(maxSizeMb = 8192) {
    const w = new PbWriter();
    w.uint32(1, maxSizeMb >>> 0);
    w.bool(2, true);
    const raw = await this._rpcCall(SVC.STORAGE, METH.STORAGE_FORMAT_SD, w.finish(), { timeoutMs: 45000 });
    return decodeSdAction(raw);
  }
  async enterUsbDriveMode() {
    const raw = await this._rpcCall(SVC.STORAGE, METH.STORAGE_ENTER_USB_DRIVE_MODE);
    return decodeSdAction(raw);
  }
  async exitUsbDriveMode() {
    const raw = await this._rpcCall(SVC.STORAGE, METH.STORAGE_EXIT_USB_DRIVE_MODE);
    return decodeSdAction(raw);
  }
  async enterSdrMode() {
    const w = new PbWriter();
    w.string(1, "apps/sdr.bin");
    const raw = await this._rpcCall(SVC.STORAGE, METH.APPLY_SD_UPDATE, w.finish(), { timeoutMs: 60000 });
    return decodeOtaResponse(raw);
  }
}
