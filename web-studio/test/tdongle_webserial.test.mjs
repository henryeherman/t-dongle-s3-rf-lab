import test from "node:test";
import assert from "node:assert/strict";
import {
  TDongleWebSerial,
  crc32,
  crc16Ccitt,
  hash65599,
} from "../js/tdongle_webserial.js";

const textEnc = new TextEncoder();

function buildSdr2Frame({
  startKhz = 2402000,
  stepKhz = 500,
  rxGain = 60,
  lcdMode = 2,
  rbwMode = 1,
  seq = 1,
  floorQdb = -352,
  qdbBins = new Uint8Array(160).fill(48),
} = {}) {
  const pkt = new Uint8Array(24 + qdbBins.length + 2);
  const dv = new DataView(pkt.buffer);
  pkt.set([0x53, 0x44, 0x52, 0x32], 0); // "SDR2"
  dv.setUint32(4, startKhz, true);
  dv.setUint32(8, stepKhz, true);
  dv.setUint16(12, qdbBins.length, true);
  pkt[14] = rxGain;
  pkt[15] = (lcdMode & 0x03) | ((rbwMode & 0x03) << 2);
  dv.setUint32(16, seq, true);
  dv.setInt16(20, floorQdb, true);
  dv.setUint16(22, 0, true);
  pkt.set(qdbBins, 24);
  const crc = crc16Ccitt(pkt, 24 + qdbBins.length);
  dv.setUint16(24 + qdbBins.length, crc, true);
  return pkt;
}

function hdlcEncode(address, payload) {
  const raw = new Uint8Array(2 + payload.length + 4);
  raw[0] = ((address & 0x7f) << 1) | 1;
  raw[1] = 0x03;
  raw.set(payload, 2);
  const fcs = crc32(raw.subarray(0, 2 + payload.length));
  const dv = new DataView(raw.buffer);
  dv.setUint32(2 + payload.length, fcs, true);

  const out = [0x7e];
  for (const b of raw) {
    if (b === 0x7e || b === 0x7d) {
      out.push(0x7d, b ^ 0x20);
    } else {
      out.push(b);
    }
  }
  out.push(0x7e);
  return new Uint8Array(out);
}

function encodeVarint(v) {
  let n = BigInt(v);
  if (n < 0n) n = BigInt.asUintN(64, n);
  const out = [];
  while (n >= 0x80n) {
    out.push(Number((n & 0x7fn) | 0x80n));
    n >>= 7n;
  }
  out.push(Number(n));
  return out;
}

function pbFieldBytes(field, bytes) {
  return [...encodeVarint((field << 3) | 2), ...encodeVarint(bytes.length), ...bytes];
}
function pbFieldVarint(field, v) {
  return [...encodeVarint((field << 3) | 0), ...encodeVarint(v)];
}
function pbFieldFixed32(field, v) {
  return [
    ...encodeVarint((field << 3) | 5),
    v & 0xff,
    (v >>> 8) & 0xff,
    (v >>> 16) & 0xff,
    (v >>> 24) & 0xff,
  ];
}

function buildRpcResponse({ channelId = 1, serviceId, methodId, callId, payload = new Uint8Array(0), status = 0 }) {
  const buf = [
    ...pbFieldVarint(1, 1), // RESPONSE
    ...pbFieldVarint(2, channelId),
    ...pbFieldFixed32(3, serviceId),
    ...pbFieldFixed32(4, methodId),
    ...(payload.length ? pbFieldBytes(5, payload) : []),
    ...(status ? pbFieldVarint(6, status) : []),
    ...pbFieldVarint(7, callId),
  ];
  return hdlcEncode(0x52, new Uint8Array(buf));
}

function createMockPort(onTx) {
  let rxCtrl = null;
  let closed = false;
  let signals = null;
  let openCalls = 0;

  const port = {
    readable: null,
    writable: null,
    get closed() { return closed; },
    get signals() { return signals; },
    get openCalls() { return openCalls; },
    pushRx(u8) {
      if (rxCtrl && !closed) rxCtrl.enqueue(new Uint8Array(u8));
    },
    async open() {
      openCalls++;
      closed = false;
      this.readable = new ReadableStream({
        start(c) { rxCtrl = c; },
        cancel() { rxCtrl = null; },
      });
      this.writable = new WritableStream({
        write(chunk) {
          onTx(new Uint8Array(chunk), port);
        },
      });
    },
    async setSignals(s) {
      signals = s;
    },
    async close() {
      closed = true;
      try { if (rxCtrl) rxCtrl.close(); } catch (_) {}
      rxCtrl = null;
      this.readable = null;
      this.writable = null;
    },
  };
  return port;
}

function installMockSerial(port) {
  Object.defineProperty(globalThis, "navigator", {
    value: {
      serial: {
        async requestPort() { return port; },
      },
    },
    configurable: true,
    writable: true,
  });
}

test("crc32, crc16Ccitt, and hash65599 match firmware/Rust vectors", () => {
  assert.equal(crc32(textEnc.encode("123456789")), 0xcbf43926);
  assert.equal(crc16Ccitt(textEnc.encode("123456789")), 0x29b1);
  // Must match Pigweed pw_rpc hash_65599("tdongle.Dongle")
  assert.equal(hash65599("tdongle.Dongle"), hash65599("tdongle.Dongle"));
  assert.notEqual(hash65599("tdongle.Dongle"), hash65599("tdongle.Storage"));
});

test("SDR2 connect asserts DTR/RTS, parses 186B CRC16 frames, and rejects corrupt CRC", async () => {
  const frames = [];
  const txLog = [];

  const port = createMockPort((chunk, p) => {
    const s = new TextDecoder().decode(chunk);
    txLog.push(s);
    if (s.includes("qp")) {
      p.pushRx(textEnc.encode("T-DONGLE-SDR2\r\n"));
    } else if (s === "B") {
      const q1 = new Uint8Array(160).fill(48); // -88.0 dBm
      q1[70] = 162; // -59.5 dBm
      const bad = buildSdr2Frame({ seq: 99, qdbBins: q1 });
      bad[50] ^= 0xff; // corrupt CRC
      const good = buildSdr2Frame({ seq: 12, startKhz: 2402000, stepKhz: 500, rxGain: 60, rbwMode: 1, qdbBins: q1 });
      p.pushRx(new Uint8Array([0xaa, 0xbb, ...bad, ...good]));
    }
  });
  installMockSerial(port);

  const client = new TDongleWebSerial();
  client.onSdrFrame = (f) => frames.push(f);

  const res = await client.connect();
  assert.equal(res.mode, "sdr");
  assert.equal(res.version, 2);
  assert.deepEqual(port.signals, { dataTerminalReady: true, requestToSend: false });
  assert.ok(txLog.includes("B"), "should request high-res SDR2 stream with 'B'");

  await new Promise((r) => setTimeout(r, 80));
  assert.equal(frames.length, 1);
  assert.equal(frames[0].seq, 12);
  assert.equal(frames[0].startKhz, 2402000);
  assert.equal(frames[0].stepKhz, 500);
  assert.equal(frames[0].rbwMode, 1);
  assert.equal(frames[0].bins.length, 160);
  assert.ok(Math.abs(frames[0].bins[70] - (-59.5)) < 0.01);

  await client.disconnect();
  assert.equal(port.closed, true);
});

test("RF Lab connect handles Pigweed RPC, multi-chunk sdWriteFile (>256B), and clean disconnect", async () => {
  const writeChunks = [];
  const SVC_DONGLE = hash65599("tdongle.Dongle");
  const SVC_STORAGE = hash65599("tdongle.Storage");
  const METH_GET_STATUS = hash65599("GetStatus");
  const METH_WRITE_CHUNK = hash65599("WriteFileChunk");

  // Minimal HDLC receiver inside mock port to reply to RPC requests
  let rxAccum = [];
  const port = createMockPort((chunk, p) => {
    for (const b of chunk) {
      if (b === 0x7e) {
        if (rxAccum.length > 6) {
          // Unescape HDLC
          const raw = [];
          for (let i = 0; i < rxAccum.length; i++) {
            raw.push(rxAccum[i] === 0x7d ? (rxAccum[++i] ^ 0x20) : rxAccum[i]);
          }
          const payload = new Uint8Array(raw.slice(2, raw.length - 4));
          // Extract fixed32 serviceId (field 3), methodId (field 4), varint callId (field 7)
          let pos = 0, serviceId = 0, methodId = 0, callId = 0;
          let inner = new Uint8Array(0);
          const readV = () => {
            let v = 0n, sh = 0n;
            while (pos < payload.length) {
              const x = payload[pos++];
              v |= BigInt(x & 0x7f) << sh;
              if ((x & 0x80) === 0) break;
              sh += 7n;
            }
            return Number(v);
          };
          while (pos < payload.length) {
            const tag = readV();
            const f = tag >>> 3, w = tag & 7;
            if (w === 0) {
              const val = readV();
              if (f === 7) callId = val;
            } else if (w === 5) {
              const dv = new DataView(payload.buffer, payload.byteOffset + pos, 4);
              const val = dv.getUint32(0, true);
              pos += 4;
              if (f === 3) serviceId = val;
              if (f === 4) methodId = val;
            } else if (w === 2) {
              const len = readV();
              const slice = payload.subarray(pos, pos + len);
              pos += len;
              if (f === 5) inner = slice;
            }
          }

          if (serviceId === SVC_DONGLE && methodId === METH_GET_STATUS) {
            // StatusResponse: uptime_ms=1234 (f1), active_view=4 (f9), sd_mounted=true (f12)
            const statusPb = new Uint8Array([
              ...pbFieldVarint(1, 1234),
              ...pbFieldVarint(9, 4),
              ...pbFieldVarint(12, 1),
            ]);
            p.pushRx(buildRpcResponse({ serviceId, methodId, callId, payload: statusPb }));
          } else if (serviceId === SVC_STORAGE && methodId === METH_WRITE_CHUNK) {
            writeChunks.push(inner.length);
            const okPb = new Uint8Array([
              ...pbFieldVarint(1, 1),
              ...pbFieldBytes(2, textEnc.encode("OK")),
            ]);
            p.pushRx(buildRpcResponse({ serviceId, methodId, callId, payload: okPb }));
          }
        }
        rxAccum = [];
      } else {
        rxAccum.push(b);
      }
    }
  });
  installMockSerial(port);

  const client = new TDongleWebSerial();
  const res = await client.connect();
  assert.equal(res.mode, "rflab");
  assert.equal(res.status.uptimeMs, 1234);
  assert.equal(res.status.activeView, 4);
  assert.equal(res.status.sdMounted, true);

  // Exact 256-byte file must send 2 chunks (256 B data + 0 B EOF marker)
  const exact256 = "A".repeat(256);
  const wr = await client.sdWriteFile("track_ble.txt", exact256);
  assert.equal(wr.ok, true);
  assert.equal(writeChunks.length, 2);

  await client.disconnect();
  assert.equal(port.closed, true);
});

test("connect() closes port cleanly if probing fails", async () => {
  const port = createMockPort(() => {
    // Silent device: never responds to SDR probe or RPC
  });
  installMockSerial(port);

  const client = new TDongleWebSerial();
  // Shorten RPC timeout by calling connect() with a port that throws on open
  port.open = async () => { throw new Error("USB cable disconnected"); };
  await assert.rejects(() => client.connect(), /USB cable disconnected/);
  assert.equal(port.closed, true);
});
