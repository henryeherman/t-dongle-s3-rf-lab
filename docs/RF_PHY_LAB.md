# Intro to RF, Wi-Fi & Bluetooth Physical Layers
### *A Hands-On Wireless PHY Lab Grounded in Your T-Dongle S3*

![T-Dongle S3 RF Explorer](images/rf_explorer_hero.jpg)

> **Interactive Web Edition:** Open **[`docs/index.html`](index.html)** in any browser for live interactive 2.4 GHz spectrum, OFDM/GFSK wave, and Distance Radar sandboxes + a saveable Lab Checklist!

Have you ever wondered how invisible air carries a YouTube video to your laptop or music to wireless earbuds — without a single wire? That magic happens at the **Physical Layer (PHY)**: the lowest layer of wireless engineering, where digital `1`s and `0`s become real electromagnetic waves flying through space at the speed of light.

This lab walks you through **RF fundamentals**, the **Wi-Fi PHY**, the **Bluetooth Low Energy (BLE 5) PHY**, and **radio wave propagation** — with a hands-on activity for every single concept using your **T-Dongle S3** and **T-Dongle S3 Studio** (`./app/tools/gui.sh`).

> **100% Read-Only Observatory:** Every lab here is passive listening and measurement only — safe to run anywhere without disturbing any network or device.

---

## Module 1: What Is the Physical Layer (PHY)?

Wireless networking is built like a stack of layers, similar to mailing a letter:

```mermaid
flowchart TB
    L4["Application Layer — Web pages, video, chat messages"]
    L3["Network Layer (IP) — Routing addresses (e.g. 192.168.1.42 in Overview / Link)"]
    L2["MAC / Link Layer — Envelopes, MAC addresses (BSSID), beacons & turn-taking"]
    L1["Physical Layer (PHY) — Turning 1s and 0s into 2.4 GHz radio waves in the air!"]
    L4 --> L3 --> L2 --> L1
```

Your T-Dongle S3 lets you peek straight into **Layer 1 (PHY)** and **Layer 2 (MAC)**:
- **Carrier Wave:** A smooth, fast-oscillating radio sine wave (for 2.4 GHz Wi-Fi/BLE, oscillating **2,400,000,000 times per second**!).
- **Modulation:** How a transmitter "paints" `1`s and `0`s onto that wave by subtly changing its **amplitude** (height), **frequency** (pitch), or **phase** (timing shift).
- **Bandwidth:** How wide a slice of frequencies the signal occupies. Think of it like pipe diameter — wider bandwidth lets you push more bits per second, *but* leaves fewer non-overlapping lanes for neighbors.
- **SNR (Signal-to-Noise Ratio):** How loud your desired signal (`RSSI`) is compared to the background radio noise floor. High SNR = fast, clean data; low SNR = errors and slowdowns.

---

## Module 2: The 2.4 GHz ISM Band — One Shared Playground

Both **2.4 GHz Wi-Fi** and **Bluetooth** share the exact same unlicensed slice of radio spectrum: **`2.400 GHz` to `2.4835 GHz`** (83.5 MHz total — called the **ISM band**).

![The 2.4 GHz ISM Band: Wi-Fi & Bluetooth Together](images/rf_spectrum_24ghz.jpg)

Look closely at two brilliant engineering choices in that diagram:
1. **Wi-Fi channels are spaced 5 MHz apart, but each signal is 20 MHz wide!** That means Channel 1 (`2412 MHz`) spills across Channels 2 and 3. Only **Channels 1, 6, and 11** don't overlap each other.
2. **BLE's 3 Advertising Channels (`37, 38, 39`)** are super narrow (`2 MHz` wide) and sit right inside the quiet guard gaps at the edges of Wi-Fi Channels 1, 6, and 11!

### How Does Our Dongle Hear Both Wi-Fi and BLE With One Antenna?
The ESP32-S3 inside your T-Dongle S3 has **one single 2.4 GHz radio antenna** shared by both Wi-Fi and Bluetooth. Our firmware enables **ESP32 Software Coexistence (`CONFIG_ESP32_SW_COEXIST_ENABLE`)**, which rapidly slices airtime in milliseconds between the Wi-Fi radio and the BLE radio — like two musicians taking turns on one microphone so neither talks over the other!

```mermaid
sequenceDiagram
    participant AP as Nearby Wi-Fi Routers (Ch 1-13)
    participant ANT as T-Dongle S3 Shared 2.4 GHz Antenna
    participant BLE as Nearby BLE 5 Gadgets (Ch 37/38/39)
    Note over ANT: Software Coexistence Arbiter shares 1 radio
    AP->>ANT: 20 MHz Beacon frames (every 102.4 ms)
    Note over ANT: Arbiter switches radio to BLE slice (30 ms window)
    BLE->>ANT: 2 MHz Passive ADV_IND postcards (no TX!)
    Note over ANT: Arbiter switches back to Wi-Fi STA / scan slice
```

![Live 2.4 GHz SDR Waterfall captured from T-Dongle S3](images/lcd_waterfall.png)

---

### Lab Activity 1: Map Your Room's 2.4 GHz Spectrum

**Goal:** See channel width, spectral overlap, and airtime congestion with your own eyes.

1. Launch **T-Dongle S3 Studio** (`./app/tools/gui.sh`) and click the **Channels** tab (or press `BOOT` on the dongle until **Channels** appears). Click **Scan Wi-Fi Now**.
2. Hover over each bar from Channel `1` to `13` in the Rust GUI and fill in your observations:
   - Which channel has the highest **Overlap Score**? ________
   - Which channel (`1`, `6`, or `11`) did the dongle pick as **BEST**? ________
   - Are there any APs on "bad" overlapping channels (`2, 3, 4, 5, 7, 8, 9, 10`)? ________
3. Look at the bars *next* to a busy channel (for example, Channels 5 and 7 right beside a busy Channel 6). Notice they aren't zero even if 0 APs are directly on them!
   - **Why?** Because a 20 MHz Wi-Fi transmitter's energy spills ±3 channels (`75%` at ±1 channel, `50%` at ±2, `25%` at ±3). Our dongle models that exact spectral mask!
4. Now switch to the **Waterfall** tab and watch for 30 seconds.
   - **Observe:** Do any faint blue streaks flicker on and off in quieter channels? Those are distant APs whose beacons are right at the edge of the receiver's noise floor!

---

## Module 3: Inside the Wi-Fi Physical Layer (`802.11b / g / n`)

![Physical Layer Comparison: Wi-Fi OFDM vs Bluetooth LE GFSK](images/rf_modulation_wifi_vs_ble.jpg)

When you connect your dongle to Wi-Fi and run `python app/tools/console.py --link` (or check the **Link & LAN** tab), it reports a **`Link Mode`** — that's the exact Wi-Fi Physical Layer modulation being used!

| Standard | Marketing Name | Modulation Technique | Max Speed (20 MHz, 1 antenna) | How It Works (Analogy) |
|----------|----------------|----------------------|-------------------------------|------------------------|
| **802.11b** | Legacy (1999) | **DSSS** (Direct-Sequence Spread Spectrum) | 11 Mbps | One big sturdy truck spreading each bit across a 22 MHz bell curve. Still used at `1 Mbps` for long-range Wi-Fi beacons! |
| **802.11g** | Legacy (2003) | **OFDM** (64 subcarriers) | 54 Mbps | Splits the 20 MHz road into 48 tiny parallel data lanes so multipath echoes don't smear symbols together. |
| **802.11n** | **Wi-Fi 4** (2009) | **HT-OFDM** (more data subcarriers + better error coding) | 72.2 Mbps *(ESP32-S3)* | Tighter lane packing (52 data subcarriers) + smarter error-correction math. |

### Why Does Wi-Fi Slow Down When You Walk Farther Away? (Rate Adaptation)
Inside each OFDM subcarrier, Wi-Fi encodes bits onto a **constellation** (a grid of amplitude + phase points):
- **Close to the router (`-45 dBm`, high SNR):** The receiver can easily tell apart **64 different points (`64-QAM`)** → **6 bits per symbol** → blazing fast!
- **Far from the router (`-80 dBm`, low SNR):** Background noise makes those 64 tiny points blur into one another! So the Wi-Fi PHY automatically steps down to **`QPSK`** (4 points = 2 bits/symbol) or **`BPSK`** (2 points = 1 bit/symbol) — slower, but much harder for noise to corrupt.

### How Our Dongle Sees Networks Without Connecting (Beacons)
Every Wi-Fi Access Point broadcasts a **Beacon frame** roughly **10 times per second** (every `102.4 ms`), usually at the super-robust `1 Mbps` PHY rate so devices far away can still decode it. Each beacon announces the `SSID`, `BSSID`, `Channel`, supported `PHY` rates, and security (`WPA2` / `WPA3` / `MFP`). Our **APs** view simply tunes across channels 1→13 listening for those beacons!

---

### Lab Activity 2: Signal Strength vs. Distance & Latency

**Goal:** Measure how real-world RSSI changes across rooms and how it affects your Wi-Fi link.

1. Connect the dongle to your home Wi-Fi in the GUI's bottom **Zephyr Shell** drawer:
   ```
   wifi connect -s YOUR_SSID -p YOUR_PASSWORD -k 1
   ```
2. Open the **Link & LAN** tab (or press `BOOT` to **Link** on the dongle) and also run `python app/tools/console.py --link`.
3. Take readings in 3 spots and compare them:

| Location | RSSI (`dBm`) | Link Mode (`PHY`) | Gateway RTT (`ms`) | Sparkline Color |
|----------|--------------|-------------------|--------------------|-----------------|
| 1. Same room as router | | | | |
| 2. Behind 1 wall / closed door | | | | |
| 3. Farthest corner of the house | | | | |

4. **Check your results:** Every **-10 dB** drop means the router's signal arriving at your antenna is **10× weaker**! Did the Gateway RTT (ping time) get jumpier in the weakest spot? That's packet retries happening at the MAC/PHY boundary!

---

## Module 4: Inside the Bluetooth Low Energy (BLE 5) Physical Layer

Bluetooth Low Energy was engineered for a totally different superpower than Wi-Fi: **running for months or years on a tiny coin-cell battery**.

### GFSK: The Simple, Ultra-Low-Power Modulation
Instead of Wi-Fi's complex 52-subcarrier OFDM grid, BLE uses **GFSK (Gaussian Frequency-Shift Keying)** inside a skinny **2 MHz** channel:
- Shift the carrier frequency slightly **higher** (+250 kHz) → **`1`**
- Shift the carrier frequency slightly **lower** (-250 kHz) → **`0`**

That simple frequency wiggle takes far less silicon and battery power to transmit and decode than Wi-Fi!

### The 3 BLE 5 Physical Layers (PHYs)
Bluetooth 5 introduced three PHY speeds so devices can trade speed for range:
1. **LE 1M PHY (`1 Mbps`):** The universal default used by almost all everyday beacons, phones, watches, and earbuds on advertising channels `37, 38, 39`.
2. **LE 2M PHY (`2 Mbps`):** Sends data twice as fast up close — cutting radio "on-time" in half to save even more battery!
3. **LE Coded PHY (`500 kbps` or `125 kbps`):** Adds **Forward Error Correction (FEC)** — encoding every 1 bit into 2 or 8 redundant symbols so a receiver can recover weak signals from **hundreds of meters away**!

### Passive Advertising Packets (What Our `BLE 5` View Decodes)

![Live BLE 5 Passive Observer capture from T-Dongle S3](images/lcd_ble_scroll_1.png)

Our dongle runs in **100% Passive Observer mode** (`BT_LE_SCAN_TYPE_PASSIVE`): it hops across advertising channels `37 → 38 → 39` and *only receives* tiny 31-byte broadcast packets — never transmitting a single radio pulse! Inside each packet, our firmware (`src/ble_scanner.cc`) decodes:
- **MAC Address & Type (`P` Public vs `R` Random):** Phones/watches rotate a `Random` cryptographic address every ~15 minutes to stop passive tracking.
- **Manufacturer Company ID (`0xFF` AD field):** 16-bit Bluetooth SIG IDs (`0x004C` = Apple, `0x00E0` = Google, `0x0075` = Samsung, `0x02E5` = Espressif).
- **TX Power Level (`0x0A` AD field):** Some devices announce their exact transmit power in dBm right inside the packet so our Distance Radar can auto-calibrate!
- **Packet Count (`Pkts`):** Tells you the device's **advertising interval** — fast-advertising devices (phones actively pairing or nearby beacons) send ~10–30 packets in 3.5 seconds, while sleepy sensors only chirp once every 1–2 seconds!

---

### Lab Activity 3: BLE 5 Beacon Rate & Privacy Detective

**Goal:** Inspect real BLE PHY advertising behavior in your room.

1. Open the **BLE 5** tab in `T-Dongle S3 Studio` and click **Scan BLE 5** (or run `python app/tools/console.py --ble`).
2. Look at the **Pkts** (packet count) column from that 3.5-second passive window:
   - What is the **highest** packet count you see? Divide `3500 ms` by `Pkts` to estimate that device's advertising interval in milliseconds! (Example: `35 packets` ≈ `100 ms` interval!)
   - What is the **lowest** packet count (`1` or `2` packets)? That device is conserving battery with a slow 1–2 second chirp!
3. Look at the **Type** column (`Public` vs `Random`):
   - Write down one `Random` MAC address (for example, an `Apple` or `Google` device) and one `Public` MAC address.
   - Wait 15–20 minutes and click **Scan BLE 5** again. Did the `Random` address disappear and get replaced by a brand-new random MAC? You just caught **BLE Address Randomization** protecting someone's privacy in real time!

---

## Module 5: Radio Propagation Physics (Why Distance Isn't Simple!)

![How 2.4 GHz Radio Waves Travel Indoors](images/rf_propagation_physics.jpg)

Once a radio wave leaves an antenna, the physical room immediately starts reshaping it in three fascinating ways:

### 1. Path Loss (The Expanding Sphere)

```mermaid
xychart-beta
    title "Expected Wi-Fi RSSI (dBm) vs. Distance (P1m = -40 dBm)"
    x-axis "Distance (meters)" [1, 2, 4, 8, 12, 16, 20]
    y-axis "RSSI (dBm)" -95 --> -35
    line [-40, -46, -52, -58, -62, -64, -66]
    line [-40, -48, -56, -64, -69, -73, -75]
    line [-40, -51, -61, -72, -78, -82, -86]
```
*(Top line: Open Air `n=2.0` • Middle line: Typical Indoor `n=2.7` • Bottom line: Dense Walls `n=3.5`)*

![Live Distance Radar capture from T-Dongle S3](images/lcd_distance.png)
As a wave radiates outward, its energy spreads over a larger and larger sphere — just like ripples in a pond getting smaller as the circle widens:
- **Free space (`n = 2.0`):** Every time you **double** the distance, signal drops by **6 dB** (¼ the power).
- **Indoors (`n = 2.7–3.5`):** Walls and furniture eat extra energy, so doubling distance drops signal by **8–11 dB**!

Our **Distance Radar** estimates distance using the **Log-Distance Path-Loss** equation (computed in pure integer fixed-point math inside `src/distance_estimator.cc`!):

$$d \approx 10^{\frac{P_{1\text{m}} - \text{RSSI}}{10 \cdot n}}$$

### 2. Material Absorption (The Water Secret!)
Why do some materials block 2.4 GHz far worse than others?

| Material | Typical 2.4 GHz Loss | Why? |
|----------|----------------------|------|
| Drywall / Wood door | ~2–4 dB | Mostly transparent to 2.4 GHz waves |
| Glass window | ~2–3 dB | Plain glass passes RF; tinted/metalized low-E glass blocks it! |
| **Human body (~60% water)** | **~5–10 dB** | Water molecules absorb 2.45 GHz energy — the exact physics inside a microwave oven! |
| Brick / Concrete wall | ~6–12 dB | Dense mineral mass + trapped moisture |
| Metal / Foil / Fridge | ~15–30+ dB | Conductive metal reflects radio waves like a mirror |

### 3. Multipath & Half-Wavelength Fading (The 6 cm Magic Trick!)
A 2.4 GHz wave has a wavelength of:

$$\lambda = \frac{c}{f} = \frac{3 \times 10^8\text{ m/s}}{2.44 \times 10^9\text{ Hz}} \approx 12.3\text{ cm (~4.8 inches)}$$

When a radio wave bounces off walls, desks, and metal appliances, **multiple copies arrive at your antenna at slightly different times**:
- If two waves arrive **crest-on-crest** (*in phase*), they **add up** (signal spikes up!).
- Move the antenna just **half a wavelength (~6 cm / 2.5 inches)** and those same two waves can arrive **crest-on-trough** (*out of phase*) and **partially cancel each other out** (signal suddenly dips 5–10 dB!).

---

### Lab Activity 4: Material Absorption & The 6 cm Multipath Trick

**Goal:** Measure real RF absorption and witness wave interference in your living room!

1. Open **Wi-Fi APs** (or **BLE 5**) in the Rust GUI, pick a nearby router or gadget in the same room, and click **Track** to jump straight to **Distance Radar** (also watch the live RSSI number).
2. **Part A — Shielding Test:** Hold the dongle steady ~2–3 meters from the target and wait 5 seconds for the EMA reading to settle. Now place each barrier directly in the line of sight and record the drop in dBm:
   - Open air (baseline): `______ dBm`
   - Thick book / wood cutting board: `______ dBm` (change: `____ dB`)
   - Your own body (turn your back to the router): `______ dBm` (change: `____ dB`)
   - Metal cookie sheet or aluminum foil: `______ dBm` (change: `____ dB`)
3. **Part B — Half-Wavelength Multipath:** In the same spot with no barriers, slowly slide the dongle **6 cm (~2.5 inches)** left and right while watching `RSSI` on the **Link** or **Distance** screen.
   - **Notice:** Even though your distance to the router barely changed at all, RSSI shifts by several dB! You're moving between constructive and destructive interference fringes of 12.3 cm radio waves!

---

### Lab Activity 5: Calibrate Your Own House's Path-Loss Model!

**Goal:** Measure $P_{1\text{m}}$ and find the true path-loss exponent $n$ for your own building.

1. Stand **exactly 1.0 meter** (~3.3 feet) away from your Wi-Fi router with a clear line of sight.
2. Read the smoothed `RSSI` from **Distance Radar** (or `python app/tools/console.py --distance`). Write it down — that's your router's real **$P_{1\text{m}}$** (say `-43 dBm`).
3. Feed your measured calibration directly into the dongle:
   ```bash
   python app/tools/console.py --distance --dist-kind wifi --target "YOUR_ROUTER" --tx-power-1m -43 --dist-env indoor
   ```
4. Now walk to **3 meters** and **6 meters** away (with a tape measure or big ~1 m steps).
5. In the Rust GUI's **Distance Radar** panel, toggle between **`Open (2.0)`**, **`Indoor (2.7)`**, and **`Dense (3.5)`**:
   - Which exponent `n` comes closest to your real measured distance in open hallway vs. through walls?
   - Notice why our Distance Radar *always* shows an honest min–max band (like `3–6m`) alongside the **`<< CLOSER`** / **`>> FARTHER`** trend!

---

### Bonus Lab Activity 6: The 2.45 GHz Microwave Test *(With Adult Supervision)*

1. Open the **Waterfall** tab in `T-Dongle S3 Studio` near the kitchen (at a normal safe distance from the microwave).
2. Let 10–15 quiet sweeps scroll by so you see the baseline waterfall pattern.
3. Have someone heat a mug of water in the microwave for 15 seconds.
4. **Watch the Waterfall & Link RSSI:** Microwave ovens operate at **`2.45 GHz`** (right around Wi-Fi Channels 8–10). Even though a microwave's metal mesh door blocks >99.9% of the energy, the tiny fraction that leaks out is still loud enough compared to billionth-of-a-watt Wi-Fi beacons to disturb nearby 2.4 GHz reception — which is why video calls sometimes stutter when someone makes popcorn!

---

---

## Appendix: Connecting to Wi-Fi — MAC, IP & the Simplified OSI Model

So far we've mostly listened passively at the **Physical Layer (Layer 1)**. What happens the moment you actually **connect** your T-Dongle S3 to your home Wi-Fi network? Suddenly all the higher networking layers wake up on top of the radio waves!

### 1. How to Connect Your T-Dongle S3 to Wi-Fi

You can connect using the **Zephyr Shell** drawer at the bottom of **T-Dongle S3 Studio** (`./app/tools/gui.sh`):

```
wifi connect -s "YOUR_WIFI_NAME" -p "YOUR_PASSWORD" -k 1
```

Or from a terminal:

```bash
source .venv/bin/activate
python app/tools/console.py --cmd 'wifi connect -s "YOUR_WIFI_NAME" -p "YOUR_PASSWORD" -k 1'
```

*(Quick tip: `-k 1` means **WPA2-PSK**, the most common home Wi-Fi security; use `-k 3` for WPA3-SAE. Put single quotes `'...'` around the `--cmd` string in bash if your password contains special characters like `$`!)*

Once connected:
- The **Overview** header turns **green** and displays your new **IPv4 address** (like `192.168.1.42`).
- The **Link & LAN** tab shows live `SSID`, `BSSID`, `Channel`, `RSSI`, `IPv4`, `Gateway`, and unlocks **Scan /24 LAN**!

![Overview screen with green IPv4 bar once connected](images/lcd_overview_connected.png)

---

### 2. What Happens in Those 2 Seconds? (The Layer-by-Layer Handshake)

Every time a phone, laptop, or T-Dongle joins Wi-Fi, four layers work together in order:

```mermaid
sequenceDiagram
    participant D as T-Dongle S3 (MAC 50:78:7D:07:E6:78)
    participant R as Home Wi-Fi Router (Gateway 192.168.1.1)
    Note over D,R: Layer 1 (PHY) — Tune to Router Channel (e.g. Ch 6, 2437 MHz)
    D->>R: Layer 2 (MAC) — 802.11 Auth + Assoc + WPA2 4-Way Handshake
    R-->>D: Associated & Encrypted!
    D->>R: Layer 3/4 (DHCP) — "Hi! Can I borrow an IPv4 address?"
    R-->>D: "Sure! You are 192.168.1.42/24, Gateway is 192.168.1.1"
    D->>R: Layer 2/3 (ARP) — "Who has 192.168.1.1? Tell me your MAC!"
    R-->>D: "192.168.1.1 is at BSSID AA:BB:CC:DD:EE:FF"
    D->>R: Layer 3 (ICMP Ping) — Echo Request (measures RTT in ms!)
    R-->>D: Echo Reply (RTT = 4 ms)
```

---

### 3. MAC vs. IP — Why Do Devices Have *Two* Addresses?

Beginners always ask: *"If my dongle already has a MAC address, why does it also need an IP address?"* Think of mailing a letter to a friend in another city:

| Address | OSI Layer | Example on T-Dongle | Analogy | Scope |
|---------|-----------|---------------------|---------|-------|
| **MAC Address** (`BSSID` / `ETH`) | **Layer 2** (Data Link) | `50:78:7D:07:E6:78` | **Your name / apartment door number** — stays with your hardware chip! (First 3 bytes identify the maker, e.g., Espressif) | **Local hop only** — never leaves your home Wi-Fi LAN |
| **IPv4 Address** | **Layer 3** (Network) | `192.168.1.42` | **Your current street address** — changes when you move from home to school or a café! | **Routable across networks** via your Default Gateway |
| **ARP** *(The Glue!)* | Between L2 & L3 | `192.168.1.1 ↔ AA:BB:...` | **The apartment directory** in the lobby matching each street/unit IP to the physical door MAC | Used every time your dongle runs **Scan /24 LAN**! |

- **What does `/24` (Netmask `255.255.255.0`) mean?** It means all devices sharing the same first three numbers (`192.168.1.1` through `192.168.1.254`) are in your **local neighborhood (subnet)** and can talk directly using ARP + MAC addresses. Anything *outside* `192.168.1.x` gets handed to your **Default Gateway** (your router, usually `.1`) to forward out to the internet!

---

### 4. The Simplified OSI Model — Grounded in Your T-Dongle S3

Network engineers talk about the **7-layer OSI model** (or the practical **4-layer TCP/IP stack**). When your dongle sends a single `Ping` or web request, each layer wraps the message like nested Russian nesting dolls (**encapsulation**):

```mermaid
flowchart TB
    L7["L5-L7 Application (HTTP, DNS, DHCP, Pigweed RPC) — The actual data"]
    L4["L4 Transport (TCP / UDP) — Port numbers & reliability"]
    L3["L3 Network (IPv4 / ICMP) — Source & Dest IP (192.168.1.42 -> 192.168.1.1)"]
    L2["L2 Data Link (802.11 MAC / ARP) — Source & Dest MAC + WPA2 encryption"]
    L1["L1 Physical (PHY) — 2.4 GHz OFDM/GFSK radio waves flying through the air!"]
    L7 --> L4 --> L3 --> L2 --> L1
```

| Simplified Layer | OSI Layers | Real Protocols | Where You See It on T-Dongle S3 |
|------------------|------------|----------------|----------------------------------|
| **4. Application** | L5–L7 (Session, Presentation, App) | HTTP, DNS, DHCP, Pigweed RPC | `T-Dongle S3 Studio`, `console.py`, Zephyr Shell |
| **3. Transport** | L4 (Transport) | TCP (reliable streams), UDP (fast datagrams) | DHCP uses UDP ports `67/68` to hand out your IP |
| **2. Network (Internet)** | L3 (Network) | IPv4, ICMP (Ping) | Green IPv4 bar in **Overview**, Gateway & RTT in **Link**, IP column in **Scan LAN** |
| **1b. Data Link (MAC)** | L2 (Data Link) | Wi-Fi 802.11 MAC, BLE Link, ARP | **APs** (`BSSID`, `WPA2`), **BLE 5** (`Public`/`Random` MAC), **Scan LAN** (MAC column) |
| **1a. Physical (PHY)** | L1 (Physical) | 2.4 GHz OFDM, DSSS, GFSK | **Channels**, **Waterfall**, **Link** RSSI sparkline, **Distance Radar** |

---

### Lab Activity 7 (Appendix): Trace All 4 Layers on Your Own Network!

**Goal:** Watch Layer 1 (RF), Layer 2 (MAC/ARP), and Layer 3 (IPv4/ICMP) work together live.

1. Connect the dongle to your Wi-Fi using `wifi connect -s "SSID" -p "PASS" -k 1` in the GUI's **Zephyr Shell** drawer.
2. Run `net iface` in the Zephyr Shell drawer and write down:
   - Your dongle's **Layer 2 MAC (`Link addr`)**: `__________________`
   - Your dongle's **Layer 3 IPv4 (`Unicast`)**: `__________________`
   - Your **Default Gateway (`Router`)**: `__________________`
3. Switch to the **Link & LAN** tab and click **Scan /24 LAN**.
4. Pick one row in the discovered **LAN Hosts** table (like your router or laptop) and identify every layer at once:
   - **Layer 1 (PHY):** What RSSI (`dBm`) and channel is your Wi-Fi carrying this over?
   - **Layer 2 (MAC):** What 6-byte hardware MAC address answered ARP for that device?
   - **Layer 3 (IP/ICMP):** What IPv4 address did it have, and did it answer ICMP Ping (with an `RTT` in `ms`) or only ARP? *(Bonus discovery: some routers/firewalls ignore ICMP Ping for stealth — just like `ARP only` in the table — yet ARP still finds them on Layer 2!)*

---

---

## Appendix B: Inside the Hardware — What's on the Board & System Block Diagram

What makes a tiny USB stick able to scan Wi-Fi, decode Bluetooth 5, draw a live thermal waterfall, animate a pixel-art pet, and stream everything to your computer at once? Let's pop the lid off the **LilyGO T-Dongle S3** and tour both the **hardware blocks** and the **firmware stack** running inside it!

![Inside the LilyGO T-Dongle S3: Hardware Block Diagram](images/rf_hardware_block_diagram.jpg)

### 1. Hardware Block Diagram (How the Parts Wire Together)

```mermaid
flowchart TB
    ANT["2.4 GHz PCB Antenna"]
    FLASH["16 MB SPI Flash (Firmware Storage)"]
    LCD["0.96 in ST7735R Color LCD (160x80)"]
    LED["APA102 RGB Mood LED"]
    BTN["BOOT Button (GPIO 0, Active Low)"]
    SD["Hidden microSD Slot (inside USB-A plug)"]
    HOST["Host PC (Rust Studio GUI / Python CLI)"]

    subgraph SOC["ESP32-S3 SoC (Dual-Core 240 MHz + 512 KB SRAM)"]
        CPU["Xtensa LX7 CPU Cores"]
        RADIO["Shared 2.4 GHz Wi-Fi + BLE 5 Radio"]
        USB["Built-in USB-Serial/JTAG"]
    end

    ANT <-->|"RF Trace (2.4 GHz)"| RADIO
    FLASH <-->|"Quad SPI"| CPU
    CPU -->|"SPI2 (20 MHz) GPIO 1-5"| LCD
    CPU -->|"SPI3 GPIO 39-40"| LED
    BTN -->|"GPIO 0 IRQ"| CPU
    CPU <-->|"4-bit SDMMC GPIO 12-21"| SD
    USB <-->|"USB-A (Power + HDLC RPC)"| HOST
```

### 2. What Every Part on the Board Does

| Component | Bus / Pins | What It Is & Why It Matters |
|-----------|------------|-----------------------------|
| **ESP32-S3 SoC** | Center brain | Dual-core 240 MHz Xtensa LX7 microcontroller with **512 KB internal SRAM** (fast working memory where our framebuffer, scan tables, and RTOS threads live) and a shared 2.4 GHz Wi-Fi + BLE 5 radio. |
| **16 MB SPI Flash** | Dedicated Quad SPI | Non-volatile storage (keeps our ~941 KB Zephyr + Pigweed firmware even when unplugged — we're only using **5.6%** of the 16 MB!). |
| **2.4 GHz PCB Antenna** | RF trace | The tiny copper squiggle printed right on the circuit board — tuned to ~1/4 of a 2.4 GHz wavelength (~3 cm) to catch Wi-Fi and Bluetooth waves out of the air. |
| **0.96" ST7735R Color LCD** | **SPI2** (`20 MHz`) — CLK `GPIO 5`, MOSI `GPIO 3`, CS `GPIO 4`, D/C `GPIO 2`, RST `GPIO 1` | A crisp 160×80 pixel RGB565 screen (`25.6 KB` framebuffer in RAM). Every frame is painted in RAM and blasted over SPI2 in ~8 ms! |
| **APA102 RGB LED** | **SPI3** — CLK `GPIO 39`, DIN `GPIO 40` | A smart digital RGB LED that takes 24-bit color commands over 2 wires (`SPI3`), smoothly breathing with Mochi/Biscuit's live RF mood (or any manual color from the Rust GUI). |
| **BOOT Button** | **`GPIO 0`** (Active Low + Pull-Up) | Multi-purpose button: short-press while running to cycle all **8 LCD views**; hold while plugging in USB to enter ESP32-S3's built-in ROM flasher. |
| **Hidden microSD Slot** | **4-bit SDMMC** (`GPIO 12, 14, 16, 17, 18, 21`) | Cleverly tucked *inside the metal USB-A plug itself*! Ready for future logging or PCAP-style capture projects. |
| **USB-Serial/JTAG** | Built-in USB D+/D− (`GPIO 19–20`) | Gives the dongle 5 V power **and** acts as a fast virtual serial port (`/dev/ttyACM*`) carrying our Pigweed HDLC RPC commands, live screen frames, logs, and Zephyr shell over one wire. |

> **Beginner Bus Cheat Sheet:**
> - **GPIO (General-Purpose I/O):** One wire, one `HIGH` (`3.3 V`) or `LOW` (`0 V`) signal — perfect for a button!
> - **SPI (Serial Peripheral Interface):** Fast 4-wire highway (`Clock`, `Data`, `Chip Select`, `Data/Command`) — great for pushing tens of thousands of LCD pixels per second.
> - **SDMMC:** 4 parallel data lanes running up to 52 MHz for fast microSD card reads/writes.

---

### 3. Software & Firmware System Block Diagram

Hardware alone is silent until software brings it to life. Here is how our firmware (**Zephyr RTOS v4.5.1 + Google Pigweed C++20**) and host apps fit together:

```mermaid
flowchart LR
    subgraph FW["T-Dongle S3 Firmware (Zephyr RTOS + Pigweed C++20)"]
        direction TB
        MAIN["main.cc (20 Hz UI + LED Loop)"]
        VIEWS["8 LCD Views + Pet Engine + Distance LUT"]
        WIFI["wifi_analyzer.cc (APs, Ch 1-13, Waterfall, LAN)"]
        BLE["ble_scanner.cc (Passive BLE 5 Observer)"]
        RPC["rpc_server.cc + shell_mux.c (HDLC 'R' RPC / '1' Logs / Shell)"]
        MAIN --> VIEWS
        MAIN --> WIFI
        MAIN --> BLE
        RPC <--> MAIN
        RPC <--> WIFI
        RPC <--> BLE
    end

    subgraph HOST["Host Computer"]
        GUI["T-Dongle S3 Studio (Rust egui + Pure-Rust HDLC RPC)"]
        CLI["console.py / mirror.py / pytest (Python pw_rpc)"]
        FLASH["flash.sh / docker-build.sh (West + Zephyr SDK)"]
    end

    RPC <-->|"USB-Serial/JTAG (HDLC Frames)"| GUI
    RPC <-->|"USB-Serial/JTAG (HDLC Frames)"| CLI
```

- **Zephyr RTOS** runs multiple cooperative/preemptive threads at once (`main` UI/LED loop at 20 Hz, `sysworkq` background Wi-Fi/BLE scanner, `pw_rpc` HDLC server thread, and the Espressif Wi-Fi/BLE radio stacks) so scanning never freezes the screen or LED!
- **Pigweed HDLC** wraps every packet on the USB cable with a `0x7E` frame boundary, a destination address (`'R'` for RPC, `1` for debug logs), and a 32-bit CRC checksum so commands, 160×80 screen chunks, and log lines never corrupt each other.

---

## Going Further (Next Curiosities to Explore!)

Once you've finished all 6 labs, you already understand more real-world wireless PHY engineering than most people ever learn! Next topics to read about:
- **MIMO & Beamforming:** How modern routers use 2, 4, or 8 antennas to turn multipath reflections from an enemy into extra speed!
- **5 GHz & 6 GHz (Wi-Fi 6E / Wi-Fi 7):** Why higher frequencies have *dozens* of non-overlapping channels (up to 160/320 MHz wide!) but shorter wall-penetration range.
- **802.11mc Wi-Fi FTM (Fine Timing Measurement):** Measuring distance with nanosecond light-speed round-trip time instead of RSSI loudness!
- **Look inside the code!** Everything you measured is open right in this repo:
  - Channel overlap & 20 MHz spectral mask: `src/wifi_analyzer.cc`
  - Passive BLE 5 parser (`BT_DATA_TX_POWER`, vendor IDs, MAC types): `src/ble_scanner.cc`
  - Fixed-point path-loss distance math & EMA filter: `src/distance_estimator.cc`
  - Pure-Rust Pigweed HDLC/RPC client & HD visualizer: `gui/src/`
