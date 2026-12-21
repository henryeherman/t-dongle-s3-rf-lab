# T-Dongle S3 RF Explorer's Guide
### *Your Pocket Radio Lab & Beginner's Field Manual to Wireless Waves*

![T-Dongle S3 RF Explorer Hero Banner](images/rf_explorer_hero.jpg)

> **Want an interactive playground?** Open **[`docs/index.html`](index.html)** in any web browser for live 2.4 GHz channel overlap, OFDM/GFSK wave, and Distance Radar simulators + an interactive lab checklist!

Welcome! That tiny USB stick in your hand is way more than a flash drive — it's a **pocket-sized wireless observatory** powered by an ESP32-S3 computer chip, a 2.4 GHz radio (Wi-Fi + Bluetooth 5), a tiny color screen, an RGB mood LED, and a virtual pet (**Mochi** the kitten or **Biscuit** the puppy) who lives inside the radio waves around you.

This guide has three parts:
1. **The Gear & Apps** — How to use the dongle and the big-screen computer dashboard.
2. **The Invisible Ocean (RF 101)** — How Wi-Fi, Bluetooth, channels, dBm, and distance estimation actually work.
3. **5 Explorer Missions** — Fun hands-on experiments to try around the house!

> **Golden Rule — Look, Don't Touch:**
> Every feature on this dongle is **100% read-only**. It listens passively to public wireless beacons — just like a car radio listens to FM stations or your eyes look at stars. It never hacks, blocks, or interferes with anyone's network or device.

---

## Part 1: Meet Your Pocket Radio Lab

### What's Inside the T-Dongle S3?

```
  ┌─────────────────────────────────────────────┐
  │  [USB-A Plug]  ESP32-S3 (Wi-Fi + BLE 5)     │
  │  ┌──────────────────────┐   (●) RGB LED     │
  │  │  160×80 Color LCD    │   [o] BOOT Button │
  │  └──────────────────────┘                   │
  └─────────────────────────────────────────────┘
```

- **ESP32-S3 Brain + Radio:** A dual-core 240 MHz microcontroller with a built-in 2.4 GHz Wi-Fi and Bluetooth 5 LE transceiver.
- **0.96" Color LCD (160×80 pixels):** Shows live radio charts, scrolling lists, a radar scope, and your RF pet.
- **BOOT Button:** Short-press this button anytime to cycle through the **8 built-in modes**.
- **APA102 RGB LED:** Gently breathes in colors that match your pet's mood (or any custom color you choose from the computer app!).
- **USB Plug:** Powers the dongle *and* streams live telemetry, screen frames, and logs to your computer over a single cable.

---

### The 8 Modes on the Dongle (`BOOT` Button)

Every short press of the **BOOT** button switches to the next mode:

```mermaid
flowchart LR
    A["1. Pet (Mochi/Biscuit)"] --> B["2. Overview"]
    B --> C["3. Channels (1-13)"]
    C --> D["4. Waterfall (SDR)"]
    D --> E["5. Wi-Fi APs (Scroll)"]
    E --> F["6. Link & Sparkline"]
    F --> G["7. Distance Radar"]
    G --> H["8. BLE 5 (Scroll)"]
    H --> A
```

| # | Mode | Live Screen | What You're Looking At |
|---|------|-------------|------------------------|
| **1** | **Pet *(Default)*** | ![Pet](images/pet_with_ble.png) | **Mochi** (kitten) or **Biscuit** (puppy). Their face, speech bubble, and LED color react live to the Wi-Fi & Bluetooth world around you — happy on strong clean Wi-Fi, stressed on crowded channels, sleepy when it's quiet, and purring/barking when booped! |
| **2** | **Overview** | ![Overview](images/lcd_overview_connected.png) | Shows the dongle's uptime clock, IP address (once connected to Wi-Fi), how many times you pressed `BOOT`, and any custom banner message you send from the computer. |
| **3** | **Channels** | ![Channels](images/lcd_channels.png) | A live bar chart of all 13 Wi-Fi channels in the 2.4 GHz band. Green = clean, Yellow = busy, Red = crowded. Highlights the **BEST** channel (`1`, `6`, or `11`) to use. |
| **4** | **Waterfall** | ![Waterfall](images/lcd_waterfall.png) | Looks like a real radio-astronomy / SDR display! The top line shows the live radio energy right now; the glowing thermal waterfall underneath scrolls downward over time so you can watch signals appear, pulse, and fade. |
| **5** | **Wi-Fi APs** | ![APs](images/lcd_aps_scroll_1.png) | Slowly scrolls through **all** nearby Wi-Fi networks (up to 48!), sorted strongest first, with channel number, color-coded signal strength (`dBm`), and a scrollbar on the right. |
| **6** | **Link** | ![Link](images/lcd_link_connected.png) | A live scrolling signal-strength graph (sparkline) over time — super helpful for spotting dead zones as you walk around a room! |
| **7** | **Distance Radar** | ![Distance](images/lcd_distance.png) | An animated pulsing radar scope that turns live signal strength into an approximate distance in meters (`~4.2m`), an honest range (`2-7m`), and a **Closer (`<<`) / Steady (`==`) / Farther (`>>`)** arrow. |
| **8** | **BLE 5** | ![BLE](images/lcd_ble_scroll_1.png) | Passively listens for nearby Bluetooth Low Energy devices (phones, earbuds, watches, smart sensors), showing their name or manufacturer (Apple, Google, Samsung, etc.), `P` (Public) vs `R` (Random) address flag, and signal strength. |

### How One USB Cable Carries Everything (Pigweed HDLC RPC)

```mermaid
flowchart LR
    subgraph Dongle["T-Dongle S3 (ESP32-S3 + Zephyr RTOS)"]
        RF["2.4 GHz Radio (Wi-Fi + BLE 5)"]
        LCD["160x80 LCD Framebuffer"]
        SH["Zephyr Shell"]
        MUX["HDLC Multiplexer"]
        RF --> MUX
        LCD --> MUX
        SH --> MUX
    end
    MUX <-->|"Single USB-Serial/JTAG Cable"| HOST["Computer: Rust GUI (gui.sh) or Python CLI (console.py)"]
```

---

### Controlling It From Your Computer

You have two great ways to talk to the dongle when it's plugged into your computer:

#### 1. T-Dongle S3 Studio — The Big-Screen Rust GUI *(Best place to start!)*

Open a terminal and run:

```bash
./app/tools/gui.sh
```

Here's what you get in the window:
- **Top Bar:** Automatically finds and connects to the dongle. Click any of the **8 view tabs** to switch both the big HD screen *and* the dongle's physical screen at once! Leave **Follow BOOT button** checked and pressing the tiny button on the dongle will flip the computer window automatically.
- **Center Canvas (HD Mode):** High-resolution, full-detail versions of every screen:
  - Hover over any bar in **Channels** to see exact AP counts and scores.
  - Search and filter all 48 networks in **Wi-Fi APs** or **BLE 5** — and click **Track** on *any* row to immediately lock the **Distance Radar** onto that exact device!
  - Click **Mochi** or **Biscuit** right on the canvas to boop them!
- **Left Sidebar:**
  - **Live Hardware LCD Mirror:** A real-time pixel-for-pixel copy of the tiny 160×80 screen, with a **Save 4× PNG** snapshot button.
  - **Quick Scans:** One-click `Scan Wi-Fi`, `Scan BLE 5`, and `Scan LAN` (when connected to your home Wi-Fi, `Scan LAN` politely discovers what devices are on the local network).
  - **RGB LED Picker:** Switch between **Auto (Pet Mood)** and any custom color you pick.
  - **Overview LCD Banner:** Type your name or a fun message to display on the dongle's Overview screen!
- **Bottom Drawer:**
  - **Zephyr Shell (RPC):** Run text commands directly on the dongle (for example, `wifi status` or connecting to home Wi-Fi with `wifi connect -s YOUR_WIFI -p YOUR_PASSWORD -k 1`).
  - **Device Logs:** Watch the live behind-the-scenes radio logs streaming off the chip.

#### 2. Terminal CLI & Firmware Tools *(When you're ready to explore deeper)*

Everything in the GUI is powered by **Pigweed RPC over HDLC** — a tiny, reliable messaging protocol that lets one USB cable carry live screen pixels, commands, and debug logs at the exact same time without mixing them up.

```bash
source .venv/bin/activate

# Print a full Wi-Fi scan, channel report, BLE scan, or distance reading:
python app/tools/console.py --scan
python app/tools/console.py --channels
python app/tools/console.py --ble
python app/tools/console.py --distance

# Lock the Distance Radar onto a specific Wi-Fi network or BLE device:
python app/tools/console.py --distance --dist-kind wifi --target "MyRouter" --dist-env indoor
python app/tools/console.py --distance --dist-kind ble --dist-env open

# Switch pet species or boop from the terminal:
python app/tools/console.py --pet puppy --boop

# If you ever edit the firmware code and want to rebuild + flash the dongle:
./app/tools/flash.sh
```

> **Tip — Switching to the Raw Console:**
> Running `python app/tools/console.py --shell` switches the USB port straight into the dongle's built-in Zephyr command prompt (`uart:~$ `). Press **`Ctrl+]`** to jump right back to RPC mode!

---

## Part 2: The Invisible Ocean — RF 101

Even though the room around you looks empty, you are actually sitting at the bottom of a bustling ocean of invisible electromagnetic waves. Here are the 5 core ideas that unlock how wireless tech works.

### 1. Radio Waves Are Just Invisible Light

Sunlight, X-rays, FM radio, Wi-Fi, and Bluetooth are **all the exact same thing** — electromagnetic waves traveling at the speed of light (~300,000 km/s, or about **30 cm every single nanosecond**!). The only difference is how fast they wiggle (**frequency**):

- **Visible red light:** wiggles ~430 *trillion* times per second (tiny microscopic wavelength).
- **2.4 GHz Wi-Fi & Bluetooth:** wiggles **2.4 billion times per second** (`2.4 GHz`). Each full wave crest-to-crest is about **12.5 cm (~5 inches)** long — roughly the width of your hand!
- **Why does wavelength matter?** Longer waves bend around walls and furniture better than shorter waves. That's why 2.4 GHz Wi-Fi reaches farther through walls than 5 GHz Wi-Fi, even though 5 GHz is faster up close.

---

### 2. Decoding `dBm` and `RSSI` (Why `-50` Beats `-80`!)

On the dongle you'll see signal strength written as negative numbers like **`-48 dBm`** or **`-82 dBm`**. That looks backwards at first, so here's the trick:

- **`RSSI`** stands for **Received Signal Strength Indicator** (how loud the radio wave is when it hits the dongle's tiny antenna).
- **`dBm`** means **decibels relative to 1 milliwatt** (`0 dBm` = 1 mW). Because radio signals spread out and get *tiny* (millionths or billionths of a watt!) by the time they cross a room, `dBm` uses negative numbers on a **logarithmic** scale:
  - **Every +3 dB = 2× as much power**
  - **Every +10 dB = 10× as much power!**

That means `-50 dBm` isn't just "a little" stronger than `-80 dBm` — it is **1,000× more radio power**!

| RSSI (`dBm`) | Color on Dongle | Real-World Feel |
|--------------|-----------------|-----------------|
| **-30 to -50** | Bright Green | Standing right next to the router — blazing strong! |
| **-50 to -60** | Green | Great signal — smooth streaming & gaming. |
| **-60 to -75** | Yellow | Decent — works fine, slower through walls. |
| **-75 to -85** | Red | Whisper-quiet — drops packets, buffering starts. |
| **Below -85** | Red | Barely detectable ghost signal from down the street. |

---

### 3. Wi-Fi Channels & The "1, 6, 11 Highway" Rule

![The 2.4 GHz ISM Band: Wi-Fi & Bluetooth Together](images/rf_spectrum_24ghz.jpg)

Think of the 2.4 GHz Wi-Fi band like a **13-lane highway**, except there's a catch: each Wi-Fi car (a **20 MHz** channel) is **4 lanes wide**!

```
Channel:  1   2   3   4   5   6   7   8   9  10  11  12  13
         [===== Ch 1 =====]
                             [===== Ch 6 =====]
                                                 [===== Ch 11 =====]
             [===== Ch 3 =====]  <-- Bumps into BOTH Ch 1 AND Ch 6!
```

- **Channels 1, 6, and 11** are the only three channels that sit side-by-side without overlapping.
- When two routers are on the *same* channel (say both on Ch 6), they can politely hear each other and take turns talking ("co-channel sharing").
- When someone parks a router on **Channel 3 or Channel 8**, its signal spills over like fuzzy static onto *both* neighboring channels — causing **adjacent-channel interference** (way worse than sharing!).
- **Reading the Waterfall:** Look at the **Waterfall** view. Each vertical stripe is a channel from `1` on the left to `13` on the right. Bright red/orange columns show heavy traffic; deep navy-blue columns are wide-open quiet spectrum!

---

### 4. Wi-Fi vs. Bluetooth Low Energy (BLE 5)

![Physical Layer Comparison: Wi-Fi OFDM vs Bluetooth LE GFSK](images/rf_modulation_wifi_vs_ble.jpg)

Surprise: **Bluetooth lives in the exact same 2.4 GHz neighborhood as Wi-Fi!** How do they avoid crashing into each other?

| Feature | Wi-Fi (2.4 GHz) | Bluetooth Low Energy (BLE 5) |
|---------|-----------------|------------------------------|
| **Analogy** | Big cargo truck | Tiny zippy electric scooter |
| **Lane width** | Wide (`20 MHz`) | Super narrow (`2 MHz`) |
| **Speed vs. Battery** | Fast data, higher power | Small packets, runs for months on a coin battery |
| **How we hear it** | Routers shout "beacon" frames ~10×/sec on one channel | Devices shout tiny "advertising" postcards on 3 special channels (`37, 38, 39`) tucked *between* Wi-Fi channels `1, 6, 11`! |
| **Address Privacy** | Usually fixed hardware MAC (`BSSID`) | Phones & watches use **`R` (Random)** rotating MACs so strangers can't track them; fixed gadgets often use **`P` (Public)** MACs |

Notice how clever BLE's designers were: advertising channels 37, 38, and 39 sit right in the tiny gaps at the edges of Wi-Fi channels 1, 6, and 11!

---

### 5. How Distance Estimation Works (and Why Walls Lie!)

![How 2.4 GHz Radio Waves Travel Indoors](images/rf_propagation_physics.jpg)

Imagine holding a flashlight in a dark gym. If you know how bright the flashlight is from 1 meter away, you can guess how far away someone is just by seeing how dim the light looks. Radio waves obey the same rule (**Log-Distance Path-Loss**):

$$d \approx 10^{\frac{P_{1\text{m}} - \text{RSSI}}{10 \cdot n}}$$

- **$P_{1\text{m}}$:** How loud the signal is at 1 meter (about `-40 dBm` for Wi-Fi, `-59 dBm` for BLE — and some BLE gadgets even broadcast their exact `TX Power` so our dongle auto-calibrates!).
- **$n$ (Path-Loss Exponent):** How fast the environment eats the signal:
  - **Open (`n = 2.0`):** Clear outdoor line-of-sight.
  - **Indoor (`n = 2.7`):** Normal rooms with drywall and furniture.
  - **Dense (`n = 3.5`):** Thick concrete, brick, metal appliances, or multiple walls.

**Why does our Distance Radar show a range like `4-9m` instead of pretending to know down to the millimeter?**
Because in the real world, **obstacles absorb and bounce radio waves**:
- **Water absorbs 2.4 GHz!** A microwave oven heats food using 2.45 GHz — almost the exact same frequency as Wi-Fi. Humans are ~60% water, so standing between the dongle and a router instantly makes the router look several meters farther away!
- **Reflections (Multipath):** Radio waves bounce off metal fridges, mirrors, and foil insulation. Sometimes two bounces add up (stronger!) and sometimes they cancel out (weaker!).
- **Cool Pro Fact:** Modern phones and special routers can measure distance to ~1 meter using **Wi-Fi FTM (802.11mc)** — instead of measuring *loudness*, they time how many **nanoseconds** a radio ping takes to bounce back at the speed of light! Most home routers don't turn that on yet, so RSSI path-loss + smoothing + a "hot/cold" closer/farther trend works on *everything*.

---

## Part 3: 5 RF Explorer Missions to Try!

Grab your T-Dongle S3 (plugged into a laptop or a USB battery pack!) and test out real physics around the house:

### Mission 1: The "Human Radio Shield" Experiment
1. Switch to **Distance Radar** (or **Link** sparkline) pointing at your home Wi-Fi router.
2. Hold the dongle facing the router and note the RSSI (for example, `-58 dBm`).
3. Now turn around so **your body is directly between the dongle and the router**.
4. **Watch what happens:** Signal strength drops 5–10 dBm and estimated distance jumps! You just proved that 2.4 GHz radio waves get absorbed by water inside the human body.

### Mission 2: Be a Wi-Fi Detective
1. Open **Channels** and **Waterfall** in **T-Dongle S3 Studio** (`./app/tools/gui.sh`).
2. Look at which channels are stacked high in yellow/red and which ones are cool green/blue.
3. Hover over the bars: are any neighbor routers parked on overlapping channels like `3`, `4`, `8`, or `9`? Which of `1`, `6`, or `11` does the dongle recommend as **BEST**?

### Mission 3: Hot-or-Cold Signal Hunt
1. In the Rust GUI, open **Wi-Fi APs** or **BLE 5** and click **Scan**.
2. Pick a device in your house (like a smart speaker, game controller, or router) and click **Track**.
3. Walk slowly toward and away from it while watching the **Distance Radar** rings shift from red → yellow → green and the trend flip between **`<< CLOSER`** and **`>> FARTHER`**!
4. Try switching the environment preset between **Open**, **Indoor**, and **Dense** to see how path-loss exponent `n` changes the distance math.

### Mission 4: Catch Privacy in Action (BLE MAC Rotation)
1. Click **Scan BLE 5** in the GUI and look at the **Type** column (`Public` vs `Random`).
2. Wait ~15 minutes and scan again.
3. **What to look for:** Phones, tablets, and smartwatches use `Random` addresses that periodically scramble themselves so Bluetooth trackers in malls or airports can't follow them — while stationary beacons or older accessories often keep a permanent `Public` address.

### Mission 5: Make Mochi (or Biscuit) React!
1. Switch to the **Pet** view (on the dongle or in the GUI).
2. Watch how Mochi/Biscuit reacts when you walk from a weak dead-zone corner (`weak`) to right beside your router (`happy`), when a channel gets super crowded (`stressed`), or when you click them for a **`Boop! <3`**.
3. Try switching between **Mochi (Kitten)** and **Biscuit (Puppy)** and notice how the glowing RGB LED on the dongle changes color to match every mood!

---

## Quick Glossary

- **AP (Access Point):** A Wi-Fi router or mesh node broadcasting a network name (`SSID`).
- **BLE (Bluetooth Low Energy):** Ultra-low-power 2.4 GHz wireless protocol used by wearables, sensors, earbuds, and beacons.
- **BSSID / MAC Address:** A 6-byte hardware ID like `50:78:7D:07:E6:78` that identifies a specific radio.
- **dBm:** Logarithmic power unit for radio signals (`-40 dBm` = strong, `-85 dBm` = weak).
- **EMA (Exponential Moving Average):** A smoothing math filter that calms down jumpy raw measurements without adding much lag.
- **GHz (Gigahertz):** Billions of wave cycles per second (`2.4 GHz` = 2,400,000,000 cycles/sec).
- **HDLC / Pigweed RPC:** The framing & command protocol the dongle uses over USB so the computer can call functions on the chip and stream screen frames + logs cleanly.
- **RSSI:** Received Signal Strength Indicator — how loud a radio signal is at the receiver.
- **SSID:** The human-readable name of a Wi-Fi network (like `Home_WiFi`).
- **Waterfall:** A 2D heatmap chart showing frequency across the horizontal axis, time scrolling down the vertical axis, and signal strength as color.
